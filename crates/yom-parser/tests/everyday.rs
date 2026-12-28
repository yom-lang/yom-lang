//! Everyday simplicity parser tests (P3.22): `else if` parses as the
//! existing nested `if` inside the implicit `else:` block, shares the
//! 128-level block bound with the expanded form (including mixed
//! nesting), and malformed chains reuse the ordinary `if` diagnostics.

mod common;

use common::{codes, parse_ok, parse_source};
use yom_ast::StmtKind;
use yom_diagnostics::DiagnosticCode;

fn else_if_source() -> &'static str {
    concat!(
        "fn main():\n",
        "    let x = 2\n",
        "    if x == 1:\n",
        "        print(\"one\")\n",
        "    else if x == 2:\n",
        "        print(\"two\")\n",
        "    else:\n",
        "        print(\"other\")\n",
    )
}

fn expanded_source() -> &'static str {
    concat!(
        "fn main():\n",
        "    let x = 2\n",
        "    if x == 1:\n",
        "        print(\"one\")\n",
        "    else:\n",
        "        if x == 2:\n",
        "            print(\"two\")\n",
        "        else:\n",
        "            print(\"other\")\n",
    )
}

#[test]
fn else_if_is_a_nested_if_inside_the_else_block() {
    for source in [else_if_source(), expanded_source()] {
        let module = parse_ok(source);
        let statements = &module.functions[0].body.statements;
        assert_eq!(statements.len(), 2);
        let StmtKind::If { else_block, .. } = &statements[1].kind else {
            panic!("expected if, got {:?}", statements[1].kind);
        };
        let else_block = else_block.as_ref().expect("else block");
        assert_eq!(else_block.statements.len(), 1);
        let StmtKind::If {
            condition,
            then_block,
            else_block,
            ..
        } = &else_block.statements[0].kind
        else {
            panic!("expected nested if in else block");
        };
        assert_eq!(
            &source[condition.span.start()..condition.span.end()],
            "x == 2"
        );
        assert_eq!(then_block.statements.len(), 1);
        assert_eq!(
            else_block.as_ref().map(|block| block.statements.len()),
            Some(1)
        );
    }
}

#[test]
fn else_if_without_else_and_legacy_nesting_parse() {
    // No final else: the chain simply falls through when nothing matches.
    let module = parse_ok(concat!(
        "fn main():\n",
        "    if false:\n",
        "        let x = 1\n",
        "    else if false:\n",
        "        let x = 2\n",
    ));
    let StmtKind::If { else_block, .. } = &module.functions[0].body.statements[0].kind else {
        panic!("expected if");
    };
    let else_block = else_block.as_ref().expect("implicit else block");
    let StmtKind::If { else_block, .. } = &else_block.statements[0].kind else {
        panic!("expected nested if");
    };
    assert!(else_block.is_none());
}

#[test]
fn malformed_else_if_chains_reuse_if_diagnostics() {
    // Missing condition: the nested if reports the expected-expression
    // diagnostic on the colon, exactly like a plain `if:`.
    let (lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    if false:\n",
        "        let x = 1\n",
        "    else if:\n",
        "        let y = 2\n",
    ));
    assert!(lexed.diagnostics.is_empty());
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    assert_eq!(
        parsed.diagnostics[0].code,
        DiagnosticCode::EXPECTED_EXPRESSION
    );
    assert_eq!(
        parsed.diagnostics[0].message,
        "expected an expression, found `:`"
    );
    let span = parsed.diagnostics[0].span.expect("span");
    let source = "fn main():\n    if false:\n        let x = 1\n    else if:\n        let y = 2\n";
    assert_eq!(&source[span.start()..span.end()], ":");

    // Missing colon after the condition matches plain `if` wording.
    let missing_colon = codes(concat!(
        "fn main():\n",
        "    if false:\n",
        "        let x = 1\n",
        "    else if true\n",
        "        let y = 2\n",
    ));
    assert!(
        missing_colon.contains(&DiagnosticCode::SYNTAX_ERROR.as_str().to_owned()),
        "{missing_colon:?}"
    );

    // Missing indented block after `else if cond:` matches plain `if`.
    let (lexed, parsed) = parse_source(concat!(
        "fn main():\n",
        "    if false:\n",
        "        let x = 1\n",
        "    else if true:\n",
        "    let y = 2\n",
    ));
    assert!(lexed.diagnostics.is_empty());
    assert!(
        parsed.diagnostics.iter().any(|diagnostic| diagnostic.code
            == DiagnosticCode::EXPECTED_BLOCK
            && diagnostic.message
                == "expected an indented block after `:` (use four spaces per indentation level)"),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn misindented_else_if_is_rejected() {
    // An `else if` deeper than the owning `if` is not part of the chain.
    let found = codes(concat!(
        "fn main():\n",
        "    if true:\n",
        "        let x = 1\n",
        "        else if true:\n",
        "            let y = 2\n",
    ));
    assert!(!found.is_empty(), "misindented else if must be rejected");
}

/// An `else if` chain with `conditions` arms plus an optional final
/// `else:` at the given outer indentation wrapper depth.
fn else_if_chain(conditions: usize, final_else: bool, wrappers: usize) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..wrappers {
        source.push_str(&" ".repeat((level + 1) * 4));
        source.push_str("while false:\n");
    }
    let base = " ".repeat((wrappers + 1) * 4);
    for arm in 0..conditions {
        if arm == 0 {
            source.push_str(&base);
            source.push_str("if false:\n");
        } else {
            source.push_str(&base);
            source.push_str("else if false:\n");
        }
        source.push_str(&base);
        source.push_str("    let x = 1\n");
    }
    if final_else {
        source.push_str(&base);
        source.push_str("else:\n");
        source.push_str(&base);
        source.push_str("    let x = 1\n");
    }
    source
}

fn expanded_chain(conditions: usize, wrappers: usize) -> String {
    let mut source = String::from("fn main():\n");
    for level in 0..wrappers {
        source.push_str(&" ".repeat((level + 1) * 4));
        source.push_str("while false:\n");
    }
    for arm in 0..conditions {
        let indent = " ".repeat((wrappers + arm + 1) * 4);
        source.push_str(&indent);
        source.push_str("if false:\n");
        source.push_str(&indent);
        source.push_str("    let x = 1\n");
        source.push_str(&indent);
        source.push_str("else:\n");
    }
    source.push_str(&" ".repeat((wrappers + conditions + 1) * 4));
    source.push_str("let x = 1\n");
    source
}

fn assert_clean(source: &str, label: &str) {
    let (lexed, parsed) = parse_source(source);
    assert!(
        lexed.diagnostics.is_empty(),
        "{label}: {:?}",
        lexed.diagnostics
    );
    assert!(
        parsed.diagnostics.is_empty(),
        "{label}: {:?}",
        parsed.diagnostics
    );
}

fn assert_one_block_limit(source: &str, label: &str) {
    let (lexed, parsed) = parse_source(source);
    assert!(
        lexed.diagnostics.is_empty(),
        "{label}: {:?}",
        lexed.diagnostics
    );
    assert_eq!(
        parsed.diagnostics.len(),
        1,
        "{label}: {:?}",
        parsed.diagnostics
    );
    assert_eq!(
        parsed.diagnostics[0].code,
        DiagnosticCode::NESTING_TOO_DEEP,
        "{label}"
    );
    assert!(
        parsed.diagnostics[0].message.contains("block nesting"),
        "{label}: {}",
        parsed.diagnostics[0].message
    );
}

#[test]
fn else_if_chains_share_the_128_block_bound_with_expanded_form() {
    // A chain of 128 conditions plus its final else peaks at exactly
    // the 128 shared block levels, as does the expanded spelling.
    assert_clean(&else_if_chain(128, true, 0), "128 else-if chain");
    assert_clean(&expanded_chain(128, 0), "128 expanded chain");
    // 129 conditions exceed the bound by one block in both spellings,
    // with a single E1108 and no cascade.
    assert_one_block_limit(&else_if_chain(129, true, 0), "129 else-if chain");
    assert_one_block_limit(&expanded_chain(129, 0), "129 expanded chain");
    // A long chain reports one E1108 rather than recursing without bound.
    assert_one_block_limit(&else_if_chain(200, true, 0), "200 else-if chain");
    assert_one_block_limit(&else_if_chain(129, false, 0), "129 no-final-else");
}

#[test]
fn mixed_wrappers_and_else_if_chains_share_the_bound() {
    // 64 while wrappers plus a 64-condition chain (final else included)
    // peaks at 128 shared block levels; one more condition exceeds it.
    assert_clean(&else_if_chain(64, true, 64), "64 wrappers + 64 chain");
    assert_clean(&expanded_chain(64, 64), "64 wrappers + 64 expanded");
    assert_one_block_limit(&else_if_chain(65, true, 64), "64 wrappers + 65 chain");
    assert_one_block_limit(&expanded_chain(65, 64), "64 wrappers + 65 expanded");
}
