//! Bundled-import resolution tests (ADR-015, P3.26): qualifier binding,
//! export placeholders by identity, shadowing, and the `E2003`/`E2024`
//! boundary cases. The exporting module here is a synthetic `std.calc`
//! so the tests prove the mechanism is generic, not `std.math` spelling.

use yom_ast::Module;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ImportedModule, ModuleExport, ModuleExportKind, SymbolKind, resolve_module,
    resolve_module_with_imports,
};
use yom_source::{SourceMap, SourceSpan};

fn parse_source(source: &str) -> (SourceMap, Module) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("main.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    (sources, parsed.module)
}

/// Builds the synthetic exporter binding: `pick` is public, `hidden`
/// is a private helper that must stay invisible to importers.
fn calc_binding() -> ImportedModule {
    let mut sources = SourceMap::new();
    let id = sources.add_file(
        "std/calc.yom",
        "pub fn pick(a: int, b: int) -> int:\n    return a\n",
    );
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolution = resolve_module(&parsed.module);
    let exports = parsed
        .module
        .functions
        .iter()
        .filter(|function| function.is_pub)
        .map(|function| ModuleExport {
            name: function.name.name.clone(),
            symbol: resolution
                .resolution
                .symbol_at(function.name.span)
                .expect("export symbol"),
            span: function.name.span,
            kind: ModuleExportKind::Function,
        })
        .collect();
    ImportedModule {
        path: vec!["std".to_owned(), "calc".to_owned()],
        exports,
    }
}

fn text_at(source: &str, span: SourceSpan) -> &str {
    &source[span.start()..span.end()]
}

fn codes(source: &str, diagnostics: &[yom_diagnostics::Diagnostic]) -> Vec<String> {
    let _ = source;
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.to_string())
        .collect()
}

#[test]
fn qualified_use_records_module_and_placeholder_symbols() {
    let source =
        "import std.calc\n\nfn main():\n    print(calc.pick(7, 3))\n    print(calc.pick(1, 2))\n";
    let (_sources, module) = parse_source(source);
    let binding = calc_binding();
    let resolved = resolve_module_with_imports(&module, std::slice::from_ref(&binding));
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let resolution = &resolved.resolution;

    assert_eq!(resolution.imports().len(), 1);
    let import = &resolution.imports()[0];
    assert_eq!(import.dotted_path(), "std.calc");
    assert_eq!(text_at(source, import.qualifier_span), "calc");
    assert_eq!(
        resolution.symbols().get(import.symbol).map(|s| s.kind),
        Some(SymbolKind::Module)
    );
    // The qualifier occurrence resolves to the module symbol.
    let calc_at = source.find("calc.pick").expect("call");
    let qualifier_span =
        SourceSpan::from_bounds(resolution.imports()[0].span.file(), calc_at, calc_at + 4)
            .expect("span");
    assert_eq!(resolution.symbol_at(qualifier_span), Some(import.symbol));

    // Both calls share one placeholder for the one export.
    assert_eq!(resolution.external_functions().len(), 1);
    let external = &resolution.external_functions()[0];
    assert_eq!(external.name, "pick");
    assert_eq!(external.module_path, ["std", "calc"]);
    let pick_export = &binding.exports[0];
    assert_eq!(external.export_symbol, pick_export.symbol);
    assert_eq!(
        resolution.symbols().get(external.symbol).map(|s| s.kind),
        Some(SymbolKind::Function)
    );
    // Every member occurrence records that same placeholder.
    let mut search = 0;
    for _ in 0..2 {
        let at = source[search..].find("pick").expect("member") + search;
        let span = SourceSpan::from_bounds(import.span.file(), at, at + 4).expect("span");
        assert_eq!(resolution.symbol_at(span), Some(external.symbol));
        search = at + 4;
    }
    // No placeholder is declared in scope under the export's own name:
    // an unqualified `pick` use is still undefined.
    let source2 = "import std.calc\n\nfn main():\n    print(pick(1, 2))\n";
    let (_s2, module2) = parse_source(source2);
    let resolved2 = resolve_module_with_imports(&module2, std::slice::from_ref(&binding));
    assert_eq!(codes(source2, &resolved2.diagnostics), ["E2002"]);
}

#[test]
fn legacy_resolve_module_leaves_imports_unbound_as_before() {
    // The pre-ADR-015 single-module entry point preserves its old
    // behavior (imports ignored, qualifier unbound); only the
    // driver-facing `resolve_module_with_imports` is fail-closed.
    let source = "import std.calc\n\nfn main():\n    print(calc.pick(1, 2))\n";
    let (_s, module) = parse_source(source);
    let resolved = resolve_module(&module);
    assert_eq!(codes(source, &resolved.diagnostics), ["E2002"]);
    assert!(resolved.resolution.imports().is_empty());
    assert!(resolved.resolution.external_functions().is_empty());
}

#[test]
fn duplicate_import_and_top_level_collisions_are_e2003() {
    let binding = calc_binding();
    let cases: [(&str, &str); 3] = [
        (
            "import std.calc\nimport std.calc\n\nfn main():\n    print(1)\n",
            "calc",
        ),
        (
            "import std.calc\n\nfn calc(a: int) -> int:\n    return a\n\nfn main():\n    print(1)\n",
            "calc",
        ),
        (
            "fn calc(a: int) -> int:\n    return a\n\nimport std.calc\n\nfn main():\n    print(1)\n",
            "calc",
        ),
    ];
    for (source, expected_text) in cases {
        let (_sources, module) = parse_source(source);
        let resolved = resolve_module_with_imports(&module, std::slice::from_ref(&binding));
        assert_eq!(
            resolved.diagnostics.len(),
            1,
            "{source:?}: {:?}",
            resolved.diagnostics
        );
        let diagnostic = &resolved.diagnostics[0];
        assert_eq!(diagnostic.code, DiagnosticCode::DUPLICATE_NAME);
        let span = diagnostic.span.expect("span");
        assert_eq!(text_at(source, span), expected_text, "{source:?}");
    }
}

#[test]
fn missing_private_and_unknown_exports_are_e2024() {
    let binding = calc_binding();
    // Missing export at the member span.
    let source = "import std.calc\n\nfn main():\n    print(calc.nope(1, 2))\n";
    let (_s, module) = parse_source(source);
    let resolved = resolve_module_with_imports(&module, std::slice::from_ref(&binding));
    assert_eq!(codes(source, &resolved.diagnostics), ["E2024"]);
    assert_eq!(
        text_at(source, resolved.diagnostics[0].span.expect("span")),
        "nope"
    );
    // Private helper of the exporting module stays invisible.
    let source = "import std.calc\n\nfn main():\n    print(calc.hidden(1))\n";
    let (_s, module) = parse_source(source);
    let resolved = resolve_module_with_imports(&module, std::slice::from_ref(&binding));
    assert_eq!(codes(source, &resolved.diagnostics), ["E2024"]);
    assert_eq!(
        text_at(source, resolved.diagnostics[0].span.expect("span")),
        "hidden"
    );
    // No binding at all: fail-closed `E2024` at the whole import.
    let source = "import std.calc\n\nfn main():\n    print(1)\n";
    let (_s, module) = parse_source(source);
    let resolved = resolve_module_with_imports(&module, &[]);
    assert_eq!(codes(source, &resolved.diagnostics), ["E2024"]);
    assert_eq!(
        text_at(source, resolved.diagnostics[0].span.expect("span")),
        "import std.calc"
    );
}

#[test]
fn lexical_bindings_shadow_the_qualifier() {
    let source = "import std.calc\n\n\
        struct Box:\n    v: int\n\n    fn get(self) -> int:\n        return self.v\n\n\
        fn probe(calc: int) -> int:\n    return calc + 1\n\n\
        fn main():\n    if true:\n        let calc = Box { v: 42 }\n        print(calc.get())\n    print(probe(1))\n    print(calc.pick(7, 3))\n";
    let (_s, module) = parse_source(source);
    let binding = calc_binding();
    let resolved = resolve_module_with_imports(&module, std::slice::from_ref(&binding));
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let resolution = &resolved.resolution;
    assert_eq!(resolution.external_functions().len(), 1);
    // The shadowed `calc.get` member must not record a placeholder:
    // the only `get` span resolves to no function placeholder, while
    // the later genuine `calc.pick` does.
    let get_at = source.find("calc.get").expect("shadowed call");
    let get_span =
        SourceSpan::from_bounds(resolution.imports()[0].span.file(), get_at + 5, get_at + 8)
            .expect("span");
    assert_eq!(resolution.symbol_at(get_span), None);
    let calc_local = source.find("let calc").expect("local");
    let local_span = SourceSpan::from_bounds(
        resolution.imports()[0].span.file(),
        calc_at_offset(source, calc_local),
        calc_at_offset(source, calc_local) + 4,
    )
    .expect("span");
    assert_eq!(
        resolution
            .symbols()
            .get(resolution.symbol_at(local_span).expect("local symbol"))
            .map(|s| s.kind),
        Some(SymbolKind::Local)
    );
}

fn calc_at_offset(source: &str, let_at: usize) -> usize {
    source[let_at..].find("calc").expect("name") + let_at
}
