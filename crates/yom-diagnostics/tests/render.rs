//! Integration and snapshot tests for human and JSON diagnostic rendering.

use serde_json::Value;
use yom_diagnostics::{
    Applicability, DIAGNOSTIC_SCHEMA_VERSION, Diagnostic, DiagnosticCode, Fix, RelatedDiagnostic,
    render_human, render_json,
};
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_test_support::assert_snapshot;

const SNAPSHOT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots");
const MAIN_SOURCE: &str = "fn main():\n    let val = \"hello!\"\n    let name = val\n";

fn span(file: SourceId, start: usize, end: usize) -> SourceSpan {
    SourceSpan::from_bounds(file, start, end).expect("valid span bounds")
}

fn main_sources() -> (SourceMap, SourceId) {
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", MAIN_SOURCE);
    (sources, file)
}

fn use_after_move(file: SourceId) -> Diagnostic {
    // Bytes 42..46 of MAIN_SOURCE are `name` on line 3, column 9.
    Diagnostic::error(DiagnosticCode::new("E2001"), "use after move").with_span(span(file, 42, 46))
}

fn full_diagnostics(file: SourceId) -> Vec<Diagnostic> {
    vec![
        use_after_move(file)
            .with_related(RelatedDiagnostic::new(
                "value moved here",
                Some(span(file, 19, 22)),
            ))
            .with_related(RelatedDiagnostic::new("note without location", None))
            .with_fix(Fix::new(
                "clone the value",
                span(file, 42, 46),
                "val.clone()",
                Applicability::MaybeIncorrect,
            )),
        Diagnostic::warning(DiagnosticCode::new("W0001"), "unused variable `x`"),
        Diagnostic::note(
            DiagnosticCode::new("N0001"),
            "compilation stopped after errors",
        ),
    ]
}

#[test]
fn json_matches_the_documented_schema_example() {
    let (sources, file) = main_sources();
    let json = render_json(&[use_after_move(file)], &sources);

    assert_eq!(
        json,
        concat!(
            r#"{"schema_version":1,"diagnostics":[{"code":"E2001","severity":"error","#,
            r#""message":"use after move","span":{"file":"src/main.yom","start":42,"end":46},"#,
            r#""related":[],"fixes":[]}]}"#,
            "\n"
        )
    );
    assert_snapshot(SNAPSHOT_DIR, "json_basic.json", &json);

    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    assert_eq!(parsed["schema_version"], DIAGNOSTIC_SCHEMA_VERSION);
    let diagnostic = &parsed["diagnostics"][0];
    assert_eq!(diagnostic["code"], "E2001");
    assert_eq!(diagnostic["severity"], "error");
    assert_eq!(diagnostic["message"], "use after move");
    assert_eq!(diagnostic["span"]["file"], "src/main.yom");
    assert_eq!(diagnostic["span"]["start"], 42);
    assert_eq!(diagnostic["span"]["end"], 46);
    assert_eq!(diagnostic["related"], Value::Array(Vec::new()));
    assert_eq!(diagnostic["fixes"], Value::Array(Vec::new()));
}

#[test]
fn human_basic_diagnostic_matches_snapshot() {
    let (sources, file) = main_sources();
    let human = render_human(&[use_after_move(file)], &sources);

    assert_eq!(
        human,
        concat!(
            "error[E2001]: use after move\n",
            "  --> src/main.yom:3:9\n",
            "  |\n",
            "3 |     let name = val\n",
            "  |         ^^^^\n",
        )
    );
    assert_snapshot(SNAPSHOT_DIR, "human_basic.txt", &human);
}

#[test]
fn builtin_shadow_warning_renders_in_human_and_json() {
    // P3.25: `W2001` is a warning-severity diagnostic with the
    // declaration name span and rename guidance in its message.
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", "fn main():\n    let len = 100\n");
    // Bytes 19..22 are `len` on line 2, column 9.
    let diagnostic = Diagnostic::warning(
        DiagnosticCode::SHADOWED_BUILTIN,
        "`len` hides the built-in `len`; consider renaming this declaration",
    )
    .with_span(span(file, 19, 22));

    let human = render_human(std::slice::from_ref(&diagnostic), &sources);
    assert_eq!(
        human,
        concat!(
            "warning[W2001]: `len` hides the built-in `len`; consider renaming this declaration\n",
            "  --> src/main.yom:2:9\n",
            "  |\n",
            "2 |     let len = 100\n",
            "  |         ^^^\n",
        )
    );
    assert_snapshot(SNAPSHOT_DIR, "builtin_warning.txt", &human);

    let json = render_json(std::slice::from_ref(&diagnostic), &sources);
    assert_snapshot(SNAPSHOT_DIR, "builtin_warning.json", &json);
    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    let rendered = &parsed["diagnostics"][0];
    assert_eq!(rendered["code"], "W2001");
    assert_eq!(rendered["severity"], "warning");
    assert_eq!(rendered["span"]["start"], 19);
    assert_eq!(rendered["span"]["end"], 22);
}

#[test]
fn empty_diagnostic_lists_render_predictably() {
    let sources = SourceMap::new();

    let json = render_json(&[], &sources);
    assert_eq!(json, "{\"schema_version\":1,\"diagnostics\":[]}\n");
    assert_snapshot(SNAPSHOT_DIR, "json_empty.json", &json);

    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    assert_eq!(parsed["diagnostics"].as_array().map(Vec::len), Some(0));

    assert_eq!(render_human(&[], &sources), "");
}

#[test]
fn human_full_output_matches_snapshot() {
    let (sources, file) = main_sources();
    let human = render_human(&full_diagnostics(file), &sources);
    assert_snapshot(SNAPSHOT_DIR, "human_full.txt", &human);
}

#[test]
fn json_full_output_matches_snapshot_and_parses_back() {
    let (sources, file) = main_sources();
    let json = render_json(&full_diagnostics(file), &sources);
    assert_snapshot(SNAPSHOT_DIR, "json_full.json", &json);

    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    assert_eq!(parsed["schema_version"], 1);
    let diagnostics = parsed["diagnostics"]
        .as_array()
        .expect("diagnostics is an array");
    assert_eq!(diagnostics.len(), 3);

    let first = &diagnostics[0];
    assert_eq!(first["code"], "E2001");
    assert_eq!(first["related"][0]["message"], "value moved here");
    assert_eq!(first["related"][0]["span"]["file"], "src/main.yom");
    assert_eq!(first["related"][0]["span"]["start"], 19);
    assert_eq!(first["related"][0]["span"]["end"], 22);
    assert_eq!(first["related"][1]["message"], "note without location");
    assert_eq!(first["related"][1]["span"], Value::Null);
    assert_eq!(first["fixes"][0]["message"], "clone the value");
    assert_eq!(first["fixes"][0]["replacement"], "val.clone()");
    assert_eq!(first["fixes"][0]["applicability"], "maybe_incorrect");
    assert_eq!(first["fixes"][0]["span"]["start"], 42);
    assert_eq!(first["fixes"][0]["span"]["end"], 46);

    let second = &diagnostics[1];
    assert_eq!(second["code"], "W0001");
    assert_eq!(second["severity"], "warning");
    assert_eq!(second["span"], Value::Null);
    assert_eq!(second["related"], Value::Array(Vec::new()));
    assert_eq!(second["fixes"], Value::Array(Vec::new()));

    let third = &diagnostics[2];
    assert_eq!(third["code"], "N0001");
    assert_eq!(third["severity"], "note");
}

#[test]
fn human_output_uses_unicode_scalar_columns() {
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", "let s = \"\u{e9}\u{1f600}\u{65e5}\"\n");
    // The emoji starts at byte 11 and ends at byte 15, but at column 11..12.
    let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
        .with_span(span(file, 11, 15));
    let human = render_human(&[diagnostic], &sources);
    assert_snapshot(SNAPSHOT_DIR, "human_unicode.txt", &human);
}

#[test]
fn json_escapes_strings_and_control_characters() {
    let message =
        "quote \" backslash \\ newline \n tab \t control \u{0001} unicode \u{e9}\u{1f600}";
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", "x");
    let diagnostic =
        Diagnostic::error(DiagnosticCode::SOURCE_READ_FAILED, message).with_span(span(file, 0, 1));
    let json = render_json(&[diagnostic], &sources);

    assert_eq!(json.matches('\n').count(), 1, "only the trailing newline");
    assert!(json.contains(r#"quote \" backslash \\ newline \n tab \t control \u0001 unicode é😀"#));

    let parsed: Value = serde_json::from_str(&json).expect("escaped output is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["message"], message);
}

#[test]
fn missing_source_file_falls_back_without_panicking() {
    let sources = SourceMap::new();
    let missing = SourceId::from_index(9);
    let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
        .with_span(span(missing, 1, 3));

    let json = render_json(std::slice::from_ref(&diagnostic), &sources);
    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["span"]["file"], "<unknown>");
    assert_eq!(parsed["diagnostics"][0]["span"]["start"], 1);
    assert_eq!(parsed["diagnostics"][0]["span"]["end"], 3);

    let human = render_human(&[diagnostic], &sources);
    assert_eq!(
        human,
        "error[E2001]: use after move\n  --> <unknown>:bytes 1..3\n"
    );
}

#[test]
fn multiline_span_underlines_to_the_end_of_the_start_line() {
    let (sources, file) = main_sources();
    let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
        .with_span(span(file, 42, MAIN_SOURCE.len()));
    let human = render_human(&[diagnostic], &sources);

    assert_eq!(
        human,
        concat!(
            "error[E2001]: use after move\n",
            "  --> src/main.yom:3:9\n",
            "  |\n",
            "3 |     let name = val\n",
            "  |         ^^^^^^^^^^\n",
        )
    );
}

#[test]
fn related_note_with_missing_file_uses_unknown_fallback() {
    let (sources, file) = main_sources();
    let missing = SourceId::from_index(9);
    let diagnostic = use_after_move(file).with_related(RelatedDiagnostic::new(
        "missing note",
        Some(span(missing, 1, 3)),
    ));

    let human = render_human(std::slice::from_ref(&diagnostic), &sources);
    assert!(human.contains("  = missing note (<unknown>:bytes 1..3)\n"));

    let json = render_json(std::slice::from_ref(&diagnostic), &sources);
    let parsed: Value = serde_json::from_str(&json).expect("output is valid JSON");
    assert_eq!(
        parsed["diagnostics"][0]["related"][0]["span"]["file"],
        "<unknown>"
    );
    assert_eq!(parsed["diagnostics"][0]["related"][0]["span"]["start"], 1);
    assert_eq!(parsed["diagnostics"][0]["related"][0]["span"]["end"], 3);
}

#[test]
fn human_crlf_terminator_caret_stays_at_visible_line_end() {
    let text = "let x = 1\r\n";
    let newline = text.find('\n').expect("newline is present");
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", text);
    let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
        .with_span(span(file, newline, newline + 1));
    let human = render_human(&[diagnostic], &sources);
    let lines: Vec<&str> = human.lines().collect();

    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0], "error[E2001]: use after move");
    assert_eq!(lines[1], "  --> src/main.yom:1:11");
    assert_eq!(lines[2], "  |");
    assert_eq!(lines[3], "1 | let x = 1");
    // The caret is clamped to the visible end of `let x = 1` (column 10).
    assert_eq!(lines[4], format!("  |{}^", " ".repeat(10)));
}

#[test]
fn human_output_handles_larger_line_numbers() {
    let text = "\n".repeat(11) + "let x = 1\n";
    let offset = text.find('x').expect("x is present");
    let mut sources = SourceMap::new();
    let file = sources.add_file("src/main.yom", text);
    let diagnostic = Diagnostic::error(DiagnosticCode::new("E2001"), "use after move")
        .with_span(span(file, offset, offset + 1));
    let human = render_human(&[diagnostic], &sources);

    assert_eq!(
        human,
        concat!(
            "error[E2001]: use after move\n",
            "   --> src/main.yom:12:5\n",
            "   |\n",
            "12 | let x = 1\n",
            "   |     ^\n",
        )
    );
}
