//! Trait declaration name resolution (ADR-032, P4.04).

use yom_ast::Module;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, SymbolKind, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};

fn parse_source(source: &str) -> Module {
    let file = SourceFile::new(SourceId::from_index(0), "trait.yom", source);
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

fn codes(output: &ResolveOutput) -> Vec<String> {
    output
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn span_of(source: &str, needle: &str) -> SourceSpan {
    let start = source.find(needle).expect("needle present");
    SourceSpan::from_bounds(SourceId::from_index(0), start, start + needle.len()).unwrap()
}

#[test]
fn trait_and_method_symbols_resolve_with_contracts() {
    let source = concat!(
        "trait Shape:\n",
        "    fn area(self) -> int\n",
        "        requires self.x > 0\n",
        "        ensures result > 0\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let trait_symbol = output
        .resolution
        .symbols()
        .symbols()
        .iter()
        .find(|symbol| symbol.kind == SymbolKind::Trait)
        .expect("trait symbol");
    assert_eq!(trait_symbol.name, "Shape");
    let method_symbol = output
        .resolution
        .symbols()
        .symbols()
        .iter()
        .find(|symbol| symbol.kind == SymbolKind::TraitMethod)
        .expect("trait method symbol");
    assert_eq!(method_symbol.name, "Shape.area");
    let self_start = source.rfind("self.").expect("contract self");
    let contract_self =
        SourceSpan::from_bounds(SourceId::from_index(0), self_start, self_start + 4).unwrap();
    let resolved_self = output
        .resolution
        .symbol_at(contract_self)
        .expect("self resolved");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(resolved_self)
            .expect("self symbol")
            .kind,
        SymbolKind::Parameter
    );
    let result_span = span_of(source, "result");
    assert!(
        output
            .resolution
            .symbol_at(result_span)
            .and_then(|symbol| output.resolution.symbols().get(symbol))
            .is_some_and(|symbol| symbol.kind == SymbolKind::Result)
    );
}

#[test]
fn trait_supertrait_name_resolves_to_its_trait_symbol() {
    let source = concat!(
        "trait Base:\n    fn value(self) -> int\n",
        "trait Child extends Base:\n    fn other(self) -> int\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let extend_start = source.rfind("Base").expect("supertrait name");
    let extend_span =
        SourceSpan::from_bounds(SourceId::from_index(0), extend_start, extend_start + 4).unwrap();
    let symbol = output
        .resolution
        .symbol_at(extend_span)
        .expect("supertrait resolved");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(symbol)
            .expect("symbol")
            .kind,
        SymbolKind::Trait
    );
}

#[test]
fn trait_implementation_methods_resolve_their_bodies() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Circle:\n    radius: int\n",
        "impl Shape for Circle:\n",
        "    fn area(self) -> int:\n        return self.radius\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert!(
        output
            .resolution
            .symbols()
            .symbols()
            .iter()
            .any(|symbol| { symbol.kind == SymbolKind::Method && symbol.name == "Circle.area" })
    );
    let self_start = source.rfind("self.radius").expect("self use");
    let span =
        SourceSpan::from_bounds(SourceId::from_index(0), self_start, self_start + 4).unwrap();
    let symbol = output.resolution.symbol_at(span).expect("self resolved");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(symbol)
            .expect("symbol")
            .kind,
        SymbolKind::Parameter
    );
}

#[test]
fn trait_declarations_share_the_module_type_namespace() {
    let duplicate = resolve("trait Shape:\n    fn area(self) -> int\nstruct Shape:\n    n: int\n");
    assert_eq!(codes(&duplicate), ["E2003"]);
    let duplicate_params = resolve("trait Shape[T, T]:\n    fn area(self) -> T\n");
    assert_eq!(codes(&duplicate_params), ["E2003"]);
}
