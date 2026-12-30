//! Trait declaration checking (ADR-032, P4.04).

use std::fs;

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::TypeCheckResult;
use yom_types::check_module;

fn checked(source: &str) -> TypeCheckResult {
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
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "resolve diagnostics: {:?}",
        resolved.diagnostics
    );
    check_module(&parsed.module, &resolved.resolution)
}

fn codes(result: &TypeCheckResult) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

#[test]
fn trait_declarations_accept_generic_signatures_and_supertraits() {
    let result = checked(concat!(
        "pub trait Shape:\n",
        "    fn area(self) -> float\n",
        "    fn rename(mut self, name: string) -> string\n",
        "        requires name != \"\"\n",
        "        ensures result != \"\"\n",
        "trait Named:\n",
        "    fn name(self) -> string\n",
        "trait Fingerprint extends Named:\n",
        "    fn fingerprint(self) -> int\n",
        "trait Stream[T]:\n",
        "    fn next(mut self) -> Option[T]\n",
        "trait Combine[T] extends Named + Equatable:\n",
        "    fn merge(self, other: Self) -> Self\n",
        "    fn reset(mut self) -> Result[void, string]\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
}

#[test]
fn trait_declarations_validate_names_receivers_and_methods() {
    for (source, code) in [
        (
            "trait Display:\n    fn show(self) -> string\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "struct Ordered:\n    value: int\n",
            DiagnosticCode::BUILTIN_TYPE_REDEFINED,
        ),
        (
            "trait Shape:\n    fn area() -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Shape:\n    fn area(self) -> float\n    fn area(self) -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Shape:\n    fn area(self, missing: Missing) -> float\n",
            DiagnosticCode::UNKNOWN_TYPE,
        ),
        (
            "trait Shape extends Missing:\n    fn area(self) -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Base[T]:\n    fn value(self) -> T\ntrait Bad extends Base:\n    fn other(self) -> int\n",
            DiagnosticCode::INVALID_GENERIC,
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn trait_supertraits_detect_cycles_and_conflicting_signatures() {
    let cycle = checked(concat!(
        "trait A extends B:\n    fn a(self) -> int\n",
        "trait B extends A:\n    fn b(self) -> int\n",
    ));
    assert_eq!(codes(&cycle), ["E2028"]);
    assert!(cycle.diagnostics[0].message.contains("supertrait cycle"));

    let generic_cycle =
        checked("trait Loop[T] extends Loop[Option[T]]:\n    fn value(self) -> T\n");
    assert_eq!(codes(&generic_cycle), ["E2028"]);
    assert!(
        generic_cycle.diagnostics[0]
            .message
            .contains("supertrait cycle")
    );

    let conflict = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Text:\n    fn value(self) -> string\n",
        "trait Bad extends Base[int] + Text:\n    fn other(self) -> int\n",
    ));
    assert_eq!(codes(&conflict), ["E2028"]);
    assert!(
        conflict.diagnostics[0]
            .message
            .contains("conflicting signatures")
    );
    assert!(conflict.diagnostics[0].message.contains("value"));

    let repeated_conflict = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Bad extends Base[int] + Base[string]:\n    fn other(self) -> int\n",
    ));
    assert_eq!(codes(&repeated_conflict), ["E2028"]);
    assert!(
        repeated_conflict.diagnostics[0]
            .message
            .contains("conflicting signatures")
    );

    let child_conflict = checked(concat!(
        "trait Base:\n    fn value(self) -> int\n",
        "trait Bad extends Base:\n    fn value(self) -> string\n",
    ));
    assert_eq!(codes(&child_conflict), ["E2028"]);
    assert!(
        child_conflict.diagnostics[0]
            .message
            .contains("conflicts with the inherited signature")
    );

    let compatible = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Text:\n    fn value(self) -> string\n",
        "trait Good extends Base[string] + Text:\n    fn other(self) -> int\n",
        "trait Repeat extends Base[string] + Base[string]:\n    fn other(self) -> int\n",
        "trait Same extends Base[string]:\n    fn value(self) -> string\n",
    ));
    assert!(!compatible.has_errors(), "{:?}", compatible.diagnostics);
}

#[test]
fn trait_declarations_flow_through_the_driver() {
    let path = std::env::temp_dir().join(format!("yom-trait-{}.yom", std::process::id()));
    fs::write(
        &path,
        concat!(
            "trait Named:\n",
            "    fn name(self) -> string\n",
            "trait Greeter extends Named:\n",
            "    fn greet(self) -> string\n",
            "    fn rename(mut self, name: string) -> void\n",
            "        requires name != \"\"\n",
            "fn main():\n",
            "    print(\"ok\")\n",
        ),
    )
    .unwrap();
    let outcome = yom_driver::check_file(&path);
    fs::remove_file(path).unwrap();
    assert!(!outcome.internal, "{:?}", outcome.diagnostics);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
}
