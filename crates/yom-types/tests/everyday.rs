//! Everyday simplicity type tests (P3.22): `len`/`to_string` are
//! resolved-identity fallbacks with ordinary builtin arity, type and
//! argument-mode diagnostics; neither is admitted to contract or
//! selected-default predicates.

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

fn check_full(source: &str) -> Vec<yom_diagnostics::Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "everyday.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    // Shadow warnings (`W2001`, P3.25) are not errors: checking
    // proceeds, and this helper compares only type diagnostics.
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    check_module(&parsed.module, &resolved.resolution).diagnostics
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

fn expect_clean(source: &str) {
    let diagnostics = check_full(source);
    assert!(
        diagnostics.is_empty(),
        "expected clean, got {diagnostics:?}"
    );
}

/// Asserts the exact diagnostic list as (code, message, span text).
fn expect_exact(source: &str, expected: &[(&str, &str, &str)]) {
    let diagnostics = check_full(source);
    let actual: Vec<(String, String, String)> = diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.code.as_str().to_owned(),
                diagnostic.message.clone(),
                span_text(source, diagnostic).to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String, String)> = expected
        .iter()
        .map(|(code, message, span)| (code.to_string(), message.to_string(), span.to_string()))
        .collect();
    assert_eq!(actual, expected, "source:\n{source}");
}

#[test]
fn len_and_to_string_check_cleanly_in_ordinary_positions() {
    expect_clean(concat!(
        "fn make() -> [int; 4]:\n",
        "    return [1, 2, 3, 4]\n",
        "struct Holder:\n",
        "    values: [string; 2]\n",
        "struct Row:\n",
        "    values: [int; 2]\n",
        "fn total(values: [int; 3]) -> int:\n",
        "    return len(values)\n",
        "fn main():\n",
        "    let rows: [Row; 3] = [Row { values: [1, 2] }, Row { values: [3, 4] }, Row { values: [5, 6] }]\n",
        "    let holder = Holder { values: [\"a\", \"b\"] }\n",
        "    let a: int = len(rows)\n",
        "    let b: int = len(rows[1].values)\n",
        "    let c: int = len(holder.values)\n",
        "    let d: int = len(make())\n",
        "    let e: int = len([7, 8])\n",
        "    let s: string = to_string(a)\n",
        "    let t: string = to_string(-9223372036854775807 - 1)\n",
        "    print(s)\n",
        "    print(t)\n",
    ));
}

#[test]
fn len_and_to_string_wrong_types_are_exact() {
    expect_exact(
        "fn main():\n    print(len(1))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `int`",
            "1",
        )],
    );
    expect_exact(
        "fn main():\n    print(len(\"x\"))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `string`",
            "\"x\"",
        )],
    );
    expect_exact(
        "fn main():\n    print(len(buffer_new()))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `buffer`",
            "buffer_new()",
        )],
    );
    expect_exact(
        "fn main():\n    print(len(true))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `bool`",
            "true",
        )],
    );
    expect_exact(
        "fn main():\n    print(to_string(true))\n",
        &[("E2005", "expected `int`, found `bool`", "true")],
    );
    expect_exact(
        "fn main():\n    print(to_string(1.5))\n",
        &[("E2005", "expected `int`, found `float`", "1.5")],
    );
}

#[test]
fn len_and_to_string_arity_and_modes_are_exact() {
    expect_exact(
        "fn main():\n    print(len())\n",
        &[("E2010", "`len` expects 1 argument(s), found 0", "len()")],
    );
    expect_exact(
        "fn main():\n    print(to_string(1, 2))\n",
        &[(
            "E2010",
            "`to_string` expects 1 argument(s), found 2",
            "to_string(1, 2)",
        )],
    );
    expect_exact(
        "fn main():\n    var a: [int; 1] = [1]\n    print(len(mut a))\n",
        &[(
            "E2010",
            "`len` does not accept a `mut` argument; builtin arguments are plain reads",
            "mut a",
        )],
    );
    expect_exact(
        "fn main():\n    var a: [int; 1] = [1]\n    print(len(move a))\n",
        &[(
            "E2010",
            "`len` does not accept a `move` argument; builtin arguments are plain reads",
            "move a",
        )],
    );
    expect_exact(
        "fn main():\n    var n = 1\n    print(to_string(mut n))\n",
        &[(
            "E2010",
            "`to_string` does not accept a `mut` argument; builtin arguments are plain reads",
            "mut n",
        )],
    );
}

#[test]
fn resolved_identity_dispatches_user_and_shadowed_names() {
    // A user `to_string(string)` accepts a string the builtin would reject.
    expect_clean(concat!(
        "fn to_string(s: string) -> string:\n",
        "    return s\n",
        "fn main():\n",
        "    print(to_string(\"x\"))\n",
    ));
    // A user `len(int)` reports the user signature, not the builtin rule.
    expect_exact(
        concat!(
            "fn len(n: int) -> int:\n",
            "    return n\n",
            "fn main():\n",
            "    print(len(\"x\"))\n",
        ),
        &[("E2005", "expected `int`, found `string`", "\"x\"")],
    );
    // Locals and parameters shadow the callable fallback.
    expect_exact(
        "fn main():\n    let len = 5\n    print(len([1, 2]))\n",
        &[("E2010", "`len` is not callable", "len")],
    );
    expect_exact(
        concat!(
            "fn show(to_string: int):\n",
            "    print(to_string(1))\n",
            "fn main():\n",
            "    show(3)\n",
        ),
        &[("E2010", "`to_string` is not callable", "to_string")],
    );
    // Bare fallback names are not values.
    expect_exact(
        "fn main():\n    let x = to_string\n",
        &[(
            "E2010",
            "`to_string` is not a value; call it with `(...)` where applicable",
            "to_string",
        )],
    );
}

#[test]
fn contracts_invariants_and_selected_defaults_reject_the_new_calls() {
    expect_exact(
        concat!(
            "fn first(values: [int; 3]) -> int:\n",
            "    requires len(values) == 3\n",
            "    return values[0]\n",
            "fn main():\n",
            "    print(first([1, 2, 3]))\n",
        ),
        &[(
            "E2013",
            "contract expressions must be pure; calls are not allowed in contracts",
            "len(values)",
        )],
    );
    expect_exact(
        concat!(
            "struct Holder:\n",
            "    values: [int; 2]\n",
            "    invariant len(self.values) == 2\n",
            "fn main():\n",
            "    let h = Holder { values: [1, 2] }\n",
            "    print(h.values[0])\n",
        ),
        &[(
            "E2020",
            "invariant expressions must be pure; calls are not allowed in invariants",
            "len(self.values)",
        )],
    );
    // The same default outside a predicate is an ordinary call.
    expect_clean(concat!(
        "struct S:\n",
        "    x: string = to_string(42)\n",
        "    y: int\n",
        "fn main():\n",
        "    let s = S { y: 1 }\n",
        "    print(s.x)\n",
    ));
}

#[test]
fn len_reads_still_conflict_with_live_mut_arguments() {
    // The existing whole-root overlap rule applies through len: a
    // read of values inside len(values) conflicts with a live
    // exclusive mut argument of the same outer call.
    expect_exact(
        concat!(
            "fn pair(mut xs: [string; 2], n: int):\n",
            "    print(xs[0])\n",
            "    print(n)\n",
            "fn main():\n",
            "    var values: [string; 2] = [\"a\", \"b\"]\n",
            "    pair(mut values, len(values))\n",
        ),
        &[(
            "E2021",
            "conflicting access to `values` while a borrowed part of it is still in use; \
             use separate statements: finish using the borrowed value before the mutation, \
             or evaluate the mutating call first and store its result in a variable",
            "values",
        )],
    );
    // Completed scalar reads still snapshot before later effects.
    expect_clean(concat!(
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn pair(a: string, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    pair(to_string(n), bump(mut n))\n",
    ));
}
