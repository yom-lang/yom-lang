//! Token-kind and span snapshots for the Phase 1 lexer.

use std::path::PathBuf;

use yom_lexer::{LexResult, lex};
use yom_source::{SourceFile, SourceId};
use yom_test_support::assert_snapshot;

fn snapshot_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots")
}

fn lex_text(text: &str) -> LexResult {
    let file = SourceFile::new(SourceId::from_index(0), "snapshot.yom", text);
    lex(&file)
}

fn render(result: &LexResult) -> String {
    let mut output = String::new();
    for token in &result.tokens {
        output.push_str(&token.to_string());
        output.push('\n');
    }
    for diagnostic in &result.diagnostics {
        output.push_str(&format!(
            "DIAG {} {}..{}: {}\n",
            diagnostic.code,
            diagnostic
                .span
                .map(|span| span.start().to_string())
                .unwrap_or_else(|| "?".to_owned()),
            diagnostic
                .span
                .map(|span| span.end().to_string())
                .unwrap_or_else(|| "?".to_owned()),
            diagnostic.message
        ));
    }
    output
}

#[test]
fn snapshot_operators_keywords_and_literals() {
    let source = concat!(
        "let x = 1 + 2 * 3 - 4 / 5 % 6\n",
        "var ok = not true or false and x == 10\n",
        "if x != 0:\n",
        "    x += 1\n",
        "    x -= 2\n",
        "    return x\n",
        "else:\n",
        "    assert ok\n",
        "while x <= 3 and x >= 0 and x < 4 and x > 1:\n",
        "    x = x\n",
        "    break\n",
        "    continue\n",
        "fn f(a: int, b: bool) -> int:\n",
        "    return a\n",
        "import std.io\n",
        "test \"s\":\n",
        "    let s = \"hi\\n\\t\\\\\\\"\"\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_snapshot(snapshot_dir(), "tokens_core.snap", &render(&result));
}

#[test]
fn snapshot_indentation_dedent_and_newlines() {
    let source = concat!(
        "fn classify(value: int) -> int:\n",
        "    if value < 0:\n",
        "        return -1\n",
        "\n",
        "    # comment line\n",
        "    return 0\n",
        "\n",
        "fn main():\n",
        "    let result = classify(\n",
        "        1,\n",
        "        2\n",
        "    )\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_snapshot(snapshot_dir(), "tokens_indent.snap", &render(&result));
}

#[test]
fn snapshot_eof_dedents_and_empty_file() {
    let empty = lex_text("");
    assert!(empty.diagnostics.is_empty());
    assert_snapshot(snapshot_dir(), "tokens_empty.snap", &render(&empty));

    let no_final_newline = lex_text("fn main():\n    let x = 1");
    assert!(no_final_newline.diagnostics.is_empty());
    assert_snapshot(
        snapshot_dir(),
        "tokens_eof_dedent.snap",
        &render(&no_final_newline),
    );
}

#[test]
fn snapshot_float_and_string_tokens() {
    let source = concat!(
        "let a = 1.5\n",
        "let b = 1.foo\n",
        "let c = \"tab:\\t quote:\\\" slash:\\\\\"\n",
    );
    let result = lex_text(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_snapshot(snapshot_dir(), "tokens_literals.snap", &render(&result));
}
