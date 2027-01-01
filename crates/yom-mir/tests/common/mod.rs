//! Shared MIR test helpers.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;

use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{CollectionFacts, MirModule, VerifiedMir, lower_module, verify_module};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-1")
}

pub fn fixture(name: &str) -> String {
    fs::read_to_string(fixtures_dir().join(name)).expect("fixture readable")
}

pub fn lower_source(source: &str) -> MirModule {
    lower_source_with_facts(source).0
}

/// Lower like [`lower_source`], also returning the checker facts for the
/// standalone module so Option-producing collection operations can be
/// verified with [`yom_mir::verify_module_with_facts`].
pub fn lower_source_with_facts(source: &str) -> (MirModule, CollectionFacts) {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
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
    let facts = CollectionFacts::from_checked(&checked.info);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    (lower_module(&hir).expect("MIR lowers"), facts)
}

pub fn verified_source(source: &str) -> VerifiedMir {
    let module = lower_source(source);
    verify_module(&module).expect("MIR verifies")
}

pub fn verified_fixture(name: &str) -> VerifiedMir {
    verified_source(&fixture(name))
}
