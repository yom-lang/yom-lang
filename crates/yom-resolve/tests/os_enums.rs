//! ADR-029/ADR-030 resolver tests: the four OS enum names and
//! `JsonError` are true-absence fallbacks (resolution records
//! nothing and reports nothing when no visible binding owns the
//! spelling), while any visible binding keeps its ordinary
//! resolved meaning. The sealed-owner names `Arguments` /
//! `ProcessOutput` / `JsonValue` are not fallbacks.

use yom_ast::Module;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, SymbolKind, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};

fn parse_source(source: &str) -> Module {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    assert!(
        lexed.diagnostics.is_empty(),
        "lex diagnostics: {:?}",
        lexed.diagnostics
    );
    let parsed = parse(&lexed.tokens);
    assert!(
        parsed.diagnostics.is_empty(),
        "parse diagnostics: {:?}",
        parsed.diagnostics
    );
    parsed.module
}

fn resolve(source: &str) -> ResolveOutput {
    resolve_module(&parse_source(source))
}

fn spans_of(source: &str, needle: &str) -> Vec<SourceSpan> {
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some(index) = source[offset..].find(needle) {
        let start = offset + index;
        let end = start + needle.len();
        let is_boundary =
            |byte: Option<u8>| !matches!(byte, Some(b) if b.is_ascii_alphanumeric() || b == b'_');
        let before = if start == 0 {
            None
        } else {
            Some(source.as_bytes()[start - 1])
        };
        let after = source.as_bytes().get(end).copied();
        offset = end;
        if is_boundary(before) && is_boundary(after) {
            spans.push(
                SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid span"),
            );
        }
    }
    spans
}

fn codes(output: &ResolveOutput) -> Vec<String> {
    output
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

#[test]
fn os_enum_qualifiers_record_nothing_on_true_absence() {
    for (name, variant) in [
        ("FileError", "NotFound"),
        ("EnvError", "InvalidName"),
        ("ProcessError", "Launch"),
        ("Termination", "Exited"),
    ] {
        let source = format!("fn main():\n    let value = {name}.{variant}\n    print(1)\n");
        let output = resolve(&source);
        assert!(
            output.diagnostics.is_empty(),
            "{name}: {:?}",
            output.diagnostics
        );
        let qualifier_spans = spans_of(&source, name);
        assert_eq!(qualifier_spans.len(), 1, "{name}");
        assert_eq!(
            output.resolution.symbol_at(qualifier_spans[0]),
            None,
            "{name} fallback qualifier must record no symbol"
        );
    }

    // Bare fallback names also record nothing (the checker reports
    // the bare use itself).
    let source = "fn main():\n    let value = Termination\n    print(1)\n";
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert_eq!(
        output
            .resolution
            .symbol_at(spans_of(source, "Termination")[0]),
        None
    );

    // Match-arm qualifiers follow the same rule.
    let source = concat!(
        "fn f(status: int) -> int:\n",
        "    match status:\n",
        "        case Termination.Exited(code):\n",
        "            return code\n",
        "        case Termination.Signaled(signal):\n",
        "            return signal\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    for span in spans_of(source, "Termination") {
        assert_eq!(output.resolution.symbol_at(span), None);
    }
}

#[test]
fn visible_bindings_shadow_os_enum_fallbacks() {
    // Local binding.
    let source = "fn main():\n    let FileError = 1\n    print(FileError)\n";
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "FileError");
    assert_eq!(spans.len(), 2);
    let decl = output.resolution.symbol_at(spans[0]).expect("local decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(decl)
            .expect("local info")
            .kind,
        SymbolKind::Local
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));

    // Parameter binding.
    let source = "fn f(EnvError: int) -> int:\n    return EnvError\n";
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "EnvError");
    assert_eq!(spans.len(), 2);
    let decl = output.resolution.symbol_at(spans[0]).expect("param decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(decl)
            .expect("param info")
            .kind,
        SymbolKind::Parameter
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));

    // Module function.
    let source = concat!(
        "fn ProcessError() -> int:\n",
        "    return 1\n",
        "fn main():\n",
        "    print(ProcessError())\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "ProcessError");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("function decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(decl)
            .expect("function info")
            .kind,
        SymbolKind::Function
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));

    // Match binding named Termination shadows the qualifier inside
    // its arm body, while the qualifier itself stays unresolved.
    let source = concat!(
        "fn f(status: int) -> int:\n",
        "    match status:\n",
        "        case Termination.Exited(Termination):\n",
        "            return Termination\n",
        "        case Termination.Signaled(signal):\n",
        "            return signal\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "Termination");
    // Qualifier, binding, body use, other-arm qualifier.
    assert_eq!(spans.len(), 4);
    assert_eq!(output.resolution.symbol_at(spans[0]), None);
    let binding = output
        .resolution
        .symbol_at(spans[1])
        .expect("match binding decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(binding)
            .expect("binding info")
            .kind,
        SymbolKind::Local
    );
    assert_eq!(output.resolution.symbol_at(spans[2]), Some(binding));
    assert_eq!(output.resolution.symbol_at(spans[3]), None);
}

#[test]
fn sealed_owner_names_are_not_resolver_fallbacks() {
    for name in ["Arguments", "ProcessOutput", "JsonValue", "Child"] {
        let source = format!("fn main():\n    print({name})\n");
        let output = resolve(&source);
        assert!(
            codes(&output).iter().any(|code| code == "E2002"),
            "{name}: {:?}",
            codes(&output)
        );
        assert_eq!(
            output.resolution.symbol_at(spans_of(&source, name)[0]),
            None
        );
    }
}

#[test]
fn json_error_qualifier_records_nothing_on_true_absence() {
    for construction in ["JsonError.WrongKind", "JsonError.InvalidSyntax(1)"] {
        let source = format!("fn main():\n    let value = {construction}\n    print(1)\n");
        let output = resolve(&source);
        assert!(
            output.diagnostics.is_empty(),
            "{construction}: {:?}",
            output.diagnostics
        );
        assert_eq!(
            output
                .resolution
                .symbol_at(spans_of(&source, "JsonError")[0]),
            None,
            "JsonError fallback qualifier must record no symbol"
        );
    }

    // Bare fallback name also records nothing (the checker reports
    // the bare use itself).
    let source = "fn main():\n    let value = JsonError\n    print(1)\n";
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert_eq!(
        output
            .resolution
            .symbol_at(spans_of(source, "JsonError")[0]),
        None
    );

    // Match-arm qualifiers follow the same rule.
    let source = concat!(
        "fn f(error: int) -> int:\n",
        "    match error:\n",
        "        case JsonError.InvalidSyntax(offset):\n",
        "            return offset\n",
        "        case JsonError.WrongKind:\n",
        "            return 6\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    for span in spans_of(source, "JsonError") {
        assert_eq!(output.resolution.symbol_at(span), None);
    }
}

#[test]
fn visible_bindings_shadow_json_error_fallback() {
    // Local binding.
    let source = "fn main():\n    let JsonError = 1\n    print(JsonError)\n";
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "JsonError");
    assert_eq!(spans.len(), 2);
    let decl = output.resolution.symbol_at(spans[0]).expect("local decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(decl)
            .expect("local info")
            .kind,
        SymbolKind::Local
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));

    // Module function.
    let source = concat!(
        "fn JsonError() -> int:\n",
        "    return 1\n",
        "fn main():\n",
        "    print(JsonError())\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "JsonError");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("function decl");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(decl)
            .expect("function info")
            .kind,
        SymbolKind::Function
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
}
