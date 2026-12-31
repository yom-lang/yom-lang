//! Qualified module-call type checking tests (ADR-015, P3.26), driven
//! through a synthetic `std.calc` exporter so nothing is special-cased
//! to `std.math` spellings.

use std::collections::HashMap;

use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ImportedModule, ModuleExport, ModuleExportKind, SymbolId, resolve_module,
    resolve_module_with_imports,
};
use yom_source::{SourceMap, SourceSpan};
use yom_types::{FunctionInfo, TypeCheckResult, check_module_with_external};

struct Pipeline {
    checked: TypeCheckResult,
    resolution: yom_resolve::Resolution,
    placeholder: Option<SymbolId>,
}

fn checked_entry(entry_source: &str) -> Pipeline {
    // Exporter module in its own source file/entry.
    let mut calc_sources = SourceMap::new();
    let calc_id = calc_sources.add_file(
        "std/calc.yom",
        "pub fn pick(a: int, b: int) -> int:\n    return a\n\n\
         fn hidden(a: int) -> int:\n    return a\n",
    );
    let calc_file = calc_sources.file(calc_id).expect("file").clone();
    let calc_lexed = lex(&calc_file);
    let calc_parsed = parse(&calc_lexed.tokens);
    let calc_resolved = resolve_module(&calc_parsed.module);
    let calc_checked = yom_types::check_module(&calc_parsed.module, &calc_resolved.resolution);
    assert!(
        calc_checked.diagnostics.is_empty(),
        "{:?}",
        calc_checked.diagnostics
    );

    let binding = ImportedModule {
        path: vec!["std".to_owned(), "calc".to_owned()],
        exports: calc_parsed
            .module
            .functions
            .iter()
            .filter(|function| function.is_pub)
            .map(|function| ModuleExport {
                name: function.name.name.clone(),
                symbol: calc_resolved
                    .resolution
                    .symbol_at(function.name.span)
                    .expect("export symbol"),
                span: function.name.span,
                kind: ModuleExportKind::Function,
            })
            .collect(),
    };

    let mut sources = SourceMap::new();
    let id = sources.add_file("main.yom", entry_source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    let parsed = parse(&lexed.tokens);
    let resolved = resolve_module_with_imports(&parsed.module, std::slice::from_ref(&binding));

    let mut external: HashMap<SymbolId, FunctionInfo> = HashMap::new();
    for placeholder in resolved.resolution.external_functions() {
        let info = calc_checked
            .info
            .function_info(placeholder.export_symbol)
            .expect("export signature")
            .clone();
        external.insert(placeholder.symbol, info);
    }
    let placeholder = resolved
        .resolution
        .external_functions()
        .first()
        .map(|external| external.symbol);
    let checked = check_module_with_external(&parsed.module, &resolved.resolution, &external);
    Pipeline {
        checked,
        resolution: resolved.resolution,
        placeholder,
    }
}

fn codes(pipeline: &Pipeline) -> Vec<String> {
    pipeline
        .checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.to_string())
        .collect()
}

fn text_at(source: &str, span: SourceSpan) -> &str {
    &source[span.start()..span.end()]
}

#[test]
fn valid_qualified_call_checks_and_records_target() {
    let source = "import std.calc\n\nfn main():\n    print(calc.pick(7, 3))\n";
    let pipeline = checked_entry(source);
    assert!(
        pipeline.checked.diagnostics.is_empty(),
        "{:?}",
        pipeline.checked.diagnostics
    );
    // The whole call span (1-based line 4) records the placeholder as
    // its direct-call target, ready for HIR lowering.
    let call_at = source.find("calc.pick(7, 3)").expect("call");
    assert_eq!(
        pipeline
            .checked
            .info
            .method_target(call_span(source, call_at)),
        pipeline.placeholder
    );
    let _ = pipeline.resolution;
}

fn call_span(_source: &str, at: usize) -> SourceSpan {
    let file = yom_source::SourceId::from_index(0);
    SourceSpan::from_bounds(file, at, at + "calc.pick(7, 3)".len()).expect("span")
}

#[test]
fn wrong_argument_type_is_e2005_at_the_argument() {
    let source = "import std.calc\n\nfn main():\n    print(calc.pick(\"a\", 2))\n";
    let pipeline = checked_entry(source);
    assert_eq!(codes(&pipeline), ["E2005"]);
    let span = pipeline.checked.diagnostics[0].span.expect("span");
    assert_eq!(text_at(source, span), "\"a\"");
}

#[test]
fn wrong_argument_count_is_e2010_at_the_call() {
    let source = "import std.calc\n\nfn main():\n    print(calc.pick(1))\n";
    let pipeline = checked_entry(source);
    assert_eq!(codes(&pipeline), ["E2010"]);
    let span = pipeline.checked.diagnostics[0].span.expect("span");
    assert_eq!(text_at(source, span), "calc.pick(1)");
}

#[test]
fn bare_qualifier_and_module_call_are_e2010() {
    let source = "import std.calc\n\nfn main():\n    print(calc)\n";
    let pipeline = checked_entry(source);
    assert_eq!(codes(&pipeline), ["E2010"]);
    let span = pipeline.checked.diagnostics[0].span.expect("span");
    assert_eq!(text_at(source, span), "calc");

    let source = "import std.calc\n\nfn main():\n    print(calc())\n";
    let pipeline = checked_entry(source);
    assert_eq!(codes(&pipeline), ["E2010"]);
}

#[test]
fn contract_use_of_qualified_call_is_e2013() {
    let source = "import std.calc\n\n\
        fn positive(x: int) -> bool:\n    requires calc.pick(x, 0) >= 0\n    return true\n\n\
        fn main():\n    print(1)\n";
    let pipeline = checked_entry(source);
    assert_eq!(codes(&pipeline), ["E2013"]);
    let span = pipeline.checked.diagnostics[0].span.expect("span");
    assert_eq!(text_at(source, span), "calc.pick(x, 0)");
}

#[test]
fn local_receiver_named_like_the_module_is_not_captured() {
    // A parameter named `calc` shadows the qualifier inside `probe`;
    // arithmetic on it is ordinary, and the qualified call in `main`
    // still resolves to the export.
    let source = "import std.calc\n\n\
        fn probe(calc: int) -> int:\n    return calc + 1\n\n\
        fn main():\n    print(probe(41))\n    print(calc.pick(7, 3))\n";
    let pipeline = checked_entry(source);
    assert!(
        pipeline.checked.diagnostics.is_empty(),
        "{:?}",
        pipeline.checked.diagnostics
    );
}

#[test]
fn user_function_with_export_name_is_not_captured() {
    // The entry's own `pick` wins unqualified; the qualified spelling
    // still denotes the export, by resolved identity.
    let source = "import std.calc\n\n\
        fn pick(a: int, b: int) -> int:\n    return 999\n\n\
        fn main():\n    print(pick(1, 2))\n    print(calc.pick(1, 2))\n";
    let pipeline = checked_entry(source);
    assert!(
        pipeline.checked.diagnostics.is_empty(),
        "{:?}",
        pipeline.checked.diagnostics
    );
    assert_eq!(pipeline.resolution.external_functions().len(), 1);
}
