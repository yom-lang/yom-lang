//! Trait declaration parsing (ADR-032, P4.04).

mod common;

use common::{parse_ok, parse_source};
use yom_ast::ReceiverMode;
use yom_diagnostics::DiagnosticCode;

#[test]
fn parses_trait_signatures_supertraits_and_contracts() {
    let module = parse_ok(concat!(
        "pub trait Shape:\n",
        "    fn area(self) -> float\n",
        "    fn rename(mut self, name: string) -> string\n",
        "        requires name != \"\"\n",
        "        ensures result != \"\"\n",
        "trait Hashable extends Equatable:\n",
        "    fn hash(self) -> int\n",
        "trait Iterator[T]:\n",
        "    fn next(mut self) -> Option[T]\n",
        "trait Combine[T] extends Display + Equatable:\n",
        "    fn merge(self, other: Self) -> Self\n",
    ));
    assert_eq!(module.traits.len(), 4);
    let shape = &module.traits[0];
    assert!(shape.is_pub);
    assert_eq!(shape.name.name, "Shape");
    assert_eq!(shape.methods.len(), 2);
    assert_eq!(
        shape.methods[0].receiver.as_ref().unwrap().mode,
        ReceiverMode::Value
    );
    assert_eq!(
        shape.methods[1].receiver.as_ref().unwrap().mode,
        ReceiverMode::Mut
    );
    assert_eq!(shape.methods[1].params[0].name.name, "name");
    assert_eq!(shape.methods[1].contracts.len(), 2);

    let hashable = &module.traits[1];
    assert_eq!(hashable.supertraits.len(), 1);
    assert_eq!(hashable.supertraits[0].name.name, "Equatable");

    let iterator = &module.traits[2];
    assert_eq!(iterator.type_params[0].name, "T");
    assert_eq!(
        iterator.methods[0].return_type.as_ref().unwrap().name.name,
        "Option"
    );

    let combine = &module.traits[3];
    assert_eq!(combine.supertraits.len(), 2);
    assert_eq!(combine.supertraits[1].name.name, "Equatable");
}

#[test]
fn trait_signatures_reject_bodies_with_a_trailing_colon() {
    let (_lexed, parsed) = parse_source(concat!(
        "trait Shape:\n",
        "    fn area(self) -> float:\n",
        "        return 1.0\n",
    ));
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::SYNTAX_ERROR),
        "{:?}",
        parsed.diagnostics
    );
}

#[test]
fn trait_method_contracts_require_indented_block() {
    let (_lexed, parsed) = parse_source(concat!(
        "trait Shape:\n",
        "    fn area(self) -> float\n",
        "    requires self.x > 0\n",
    ));
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT),
        "{:?}",
        parsed.diagnostics
    );
}
