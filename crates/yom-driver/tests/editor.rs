//! Editor query tests (DX.09, interface freeze F-A3): facts come from
//! the recovered parse and the ordinary pipeline diagnostics, with no
//! code execution. Fixtures use the generated `yom new` starter shape.

use yom_driver::editor::{Analysis, analyze};

fn codes(analysis: &Analysis) -> Vec<String> {
    analysis
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

/// Byte offset just after the first occurrence of `needle`.
fn cursor_after(text: &str, needle: &str) -> usize {
    text.find(needle).expect("fixture needle") + needle.len()
}

const STARTER: &str = concat!(
    "fn add(a: int, b: int) -> int:\n",
    "    return a + b\n",
    "\n",
    "fn main():\n",
    "    print(add(2, 3))\n",
);

#[test]
fn partial_name_offers_only_the_known_declaration() {
    // The starter with `add(2, 3)` replaced by the partial name `ad`.
    let source = STARTER.replace("add(2, 3)", "ad");
    let analysis = analyze(&source, cursor_after(&source, "print(ad"));

    assert_eq!(analysis.completions, vec!["add".to_owned()]);
    assert_eq!(analysis.hover, None);
    assert_eq!(analysis.definition, None);
    // The enclosing `print` call is known even though `ad` is not.
    let signature = analysis.signature.as_ref().expect("print signature");
    assert_eq!(signature.label, "print(value) -> void");
    assert_eq!(signature.active, 0);
    assert!(
        codes(&analysis).iter().any(|code| code == "E2002"),
        "undefined partial name keeps E2002: {:?}",
        codes(&analysis)
    );
}

#[test]
fn unfinished_call_identifies_the_second_parameter() {
    let source = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    print(add(2, ",
    );
    let analysis = analyze(source, source.len());

    let signature = analysis.signature.expect("known callee signature");
    assert_eq!(signature.label, "add(a: int, b: int) -> int");
    assert_eq!(
        signature.parameters,
        vec!["a: int".to_owned(), "b: int".to_owned()]
    );
    assert_eq!(signature.active, 1);
    assert!(
        !analysis.diagnostics.is_empty(),
        "the incomplete buffer still reports its syntax errors"
    );
}

#[test]
fn hover_and_definition_on_a_call_point_to_the_declaration() {
    let cursor = cursor_after(STARTER, "print(add") - 1;
    let analysis = analyze(STARTER, cursor);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis.hover,
        Some("add(a: int, b: int) -> int".to_owned())
    );
    let declaration = STARTER.find("fn add").expect("declaration") + "fn ".len();
    assert_eq!(
        analysis.definition,
        Some(declaration..declaration + "add".len())
    );
    // The cursor is still in print's first argument, before add's '('.
    assert_eq!(analysis.signature.unwrap().label, "print(value) -> void");
}

#[test]
fn active_parameter_tracks_the_cursor_inside_a_call() {
    let first = analyze(STARTER, cursor_after(STARTER, "print(add("));
    let signature = first.signature.expect("first argument signature");
    assert_eq!(signature.active, 0);

    let second = analyze(STARTER, cursor_after(STARTER, "add(2,"));
    let signature = second.signature.expect("second argument signature");
    assert_eq!(signature.label, "add(a: int, b: int) -> int");
    assert_eq!(signature.active, 1);
}

#[test]
fn a_shadowing_local_wins_over_the_function_declaration() {
    let source = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    let add = 7\n",
        "    print(add)\n",
    );
    let analysis = analyze(source, cursor_after(source, "print(add"));

    assert_eq!(analysis.completions, vec!["add".to_owned()]);
    assert_eq!(analysis.hover, Some("add: int".to_owned()));
    let declaration = source.find("let add").expect("local declaration") + "let ".len();
    assert_eq!(
        analysis.definition,
        Some(declaration..declaration + "add".len())
    );
}

#[test]
fn inner_block_bindings_shadow_and_then_go_out_of_scope() {
    let source = concat!(
        "fn pick(value: int) -> int:\n",
        "    if value > 0:\n",
        "        let value = 2\n",
        "        return value\n",
        "    return value\n",
        "\n",
        "fn main():\n",
        "    print(pick(1))\n",
    );

    let inner = analyze(source, cursor_after(source, "        return value"));
    assert_eq!(inner.hover, Some("value: int".to_owned()));
    let inner_declaration = source.find("let value").expect("inner declaration") + "let ".len();
    assert_eq!(
        inner.definition,
        Some(inner_declaration..inner_declaration + "value".len())
    );

    let outer_cursor = cursor_after(source, "\n    return value");
    let outer = analyze(source, outer_cursor);
    let parameter_declaration = source.find("(value").expect("parameter declaration") + "(".len();
    assert_eq!(
        outer.definition,
        Some(parameter_declaration..parameter_declaration + "value".len())
    );
}

#[test]
fn out_of_scope_and_later_names_do_not_complete() {
    let source = concat!(
        "fn helper():\n",
        "    let secret = 1\n",
        "    print(secret)\n",
        "\n",
        "fn main():\n",
        "    print()\n",
        "    let later = 1\n",
        "    print(later)\n",
    );
    let analysis = analyze(source, cursor_after(source, "print()") - 1);

    assert!(
        !analysis.completions.iter().any(|name| name == "secret"),
        "another function's local must not leak: {:?}",
        analysis.completions
    );
    assert!(
        !analysis.completions.iter().any(|name| name == "later"),
        "a later local is not yet in scope: {:?}",
        analysis.completions
    );
    assert!(analysis.completions.iter().any(|name| name == "helper"));
    assert!(analysis.completions.iter().any(|name| name == "print"));
}

#[test]
fn ownership_errors_are_preserved_without_execution() {
    let source = concat!(
        "fn main():\n",
        "    let first = \"Yom\"\n",
        "    let second = first\n",
        "    print(first)\n",
    );
    let analysis = analyze(source, source.len());

    assert!(
        codes(&analysis).iter().any(|code| code == "E2001"),
        "use after move keeps E2001: {:?}",
        codes(&analysis)
    );
}

#[test]
fn hover_includes_declared_contracts() {
    let source = STARTER.replace(
        "    return",
        "    requires a >= 0\n    ensures result >= b\n    return",
    );
    let facts = analyze(&source, cursor_after(&source, "print(ad"));
    assert_eq!(
        facts.hover.as_deref(),
        Some("add(a: int, b: int) -> int\nrequires a >= 0\nensures result >= b")
    );
}

#[test]
fn contract_errors_are_preserved() {
    let source = concat!(
        "fn bad(x: int) -> int:\n",
        "    ensures print(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(bad(1))\n",
    );
    let analysis = analyze(source, source.len());

    assert!(
        codes(&analysis).iter().any(|code| code == "E2013"),
        "impure contract keeps E2013: {:?}",
        codes(&analysis)
    );
}

#[test]
fn method_call_hover_definition_and_signature_follow_the_receiver_type() {
    let source = concat!(
        "struct First:\n",
        "    value: int\n",
        "    fn choose(self, left: int, right: int) -> int:\n",
        "        requires left >= 0\n",
        "        return self.value + left + right\n",
        "\n",
        "struct Second:\n",
        "    value: int\n",
        "    fn choose(self, left: int, right: int) -> int:\n",
        "        requires right >= 0\n",
        "        return self.value - left - right\n",
        "\n",
        "fn main():\n",
        "    let first = First { value: 10 }\n",
        "    let second = Second { value: 20 }\n",
        "    print(first.choose(1, 2))\n",
        "    print(second.choose(3, 4))\n",
    );
    let first_declaration = source.find("fn choose").expect("first declaration") + "fn ".len();
    let second_declaration = source[first_declaration..]
        .find("fn choose")
        .expect("second declaration")
        + first_declaration
        + "fn ".len();

    let first = analyze(source, cursor_after(source, "first."));
    assert_eq!(
        first.hover.as_deref(),
        Some("choose(self, left: int, right: int) -> int\nrequires left >= 0")
    );
    assert_eq!(
        first.definition,
        Some(first_declaration..first_declaration + "choose".len())
    );

    let second = analyze(source, cursor_after(source, "second."));
    assert_eq!(
        second.hover.as_deref(),
        Some("choose(self, left: int, right: int) -> int\nrequires right >= 0")
    );
    assert_eq!(
        second.definition,
        Some(second_declaration..second_declaration + "choose".len())
    );

    let signature = analyze(source, cursor_after(source, "first.choose(1, "))
        .signature
        .expect("method signature");
    assert_eq!(
        signature.label,
        "choose(self, left: int, right: int) -> int"
    );
    assert_eq!(
        signature.parameters,
        vec!["left: int".to_owned(), "right: int".to_owned()]
    );
    assert_eq!(signature.active, 1);
}

#[test]
fn active_parameter_ignores_commas_in_struct_literals_and_nested_calls() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int\n",
        "\n",
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn consume(point: Point, left: int, right: int) -> int:\n",
        "    return point.x + left + right\n",
        "\n",
        "fn main():\n",
        "    let value = consume(Point { x: add(1, 2), y: 2 }, 3, 4)\n",
        "    print(value)\n",
    );
    let outer = analyze(
        source,
        cursor_after(source, "consume(Point { x: add(1, 2), y: 2 }, 3, "),
    );
    let signature = outer.signature.expect("outer call signature");
    assert_eq!(
        signature.label,
        "consume(point: Point, left: int, right: int) -> int"
    );
    assert_eq!(
        signature.parameters,
        vec![
            "point: Point".to_owned(),
            "left: int".to_owned(),
            "right: int".to_owned()
        ]
    );
    assert_eq!(signature.active, 2);

    let nested = analyze(source, cursor_after(source, "add(1,"));
    let nested_signature = nested.signature.expect("nested call signature");
    assert_eq!(nested_signature.label, "add(a: int, b: int) -> int");
    assert_eq!(nested_signature.active, 1);
}

#[test]
fn cursor_is_clamped_and_floored_to_a_character_boundary() {
    let source = format!("# \u{1f600}\n{STARTER}");
    let past_end = analyze(&source, usize::MAX);
    assert!(past_end.completions.iter().any(|name| name == "add"));

    let inside_emoji = source.find('\u{1f600}').expect("emoji") + 1;
    let analysis = analyze(&source, inside_emoji);
    assert_eq!(analysis.hover, None);
    assert_eq!(analysis.definition, None);
}
