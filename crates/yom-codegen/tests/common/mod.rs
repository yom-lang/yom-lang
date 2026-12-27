//! Shared codegen test helpers.

#![allow(dead_code)]

use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{VerifiedMir, lower_module, verify_module};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceId, SourceMap};
use yom_types::check_module;

pub fn verified_with_sources(source: &str) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let file_id = sources.add_file("test.yom", source);
    let file = sources.file(file_id).expect("file was added").clone();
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
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

pub fn single_file_map() -> SourceMap {
    let mut sources = SourceMap::new();
    sources.add_file("test.yom", "");
    sources
}

pub fn empty_verified() -> VerifiedMir {
    verify_module(&yom_mir::MirModule {
        enums: Vec::new(),
        structs: Vec::new(),
        functions: Vec::new(),
        tests: Vec::new(),
    })
    .expect("empty module verifies")
}

pub fn file_id() -> SourceId {
    SourceId::from_index(0)
}
