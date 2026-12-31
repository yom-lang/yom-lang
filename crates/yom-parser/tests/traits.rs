//! Trait declaration parsing (ADR-032, P4.04).

mod common;

use common::{parse_ok, parse_source};
use yom_ast::{ReceiverMode, StmtKind};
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
fn parses_module_qualified_types_traits_and_enum_patterns() {
    let module = parse_ok(concat!(
        "impl arithmetic.Shape for arithmetic.Point:\n",
        "    fn area(self) -> int:\n",
        "        let p: arithmetic.Point = arithmetic.Point { x: 1, y: 2 }\n",
        "        match arithmetic.Color.Red:\n",
        "            case arithmetic.Color.Red:\n",
        "                return p.x\n",
        "fn measure[T: arithmetic.Shape](p: arithmetic.Point) -> arithmetic.Point:\n",
        "    return p\n",
    ));
    let implementation = &module.impls[0];
    assert_eq!(
        implementation
            .trait_ref
            .qualifier
            .as_ref()
            .map(|ident| ident.name.as_str()),
        Some("arithmetic")
    );
    assert_eq!(implementation.trait_ref.name.name, "Shape");
    assert_eq!(
        implementation
            .target
            .qualifier
            .as_ref()
            .map(|ident| ident.name.as_str()),
        Some("arithmetic")
    );
    assert_eq!(implementation.target.name.name, "Point");
    let body = &implementation.methods[0].body.statements;
    let StmtKind::Let { ty: Some(ty), .. } = &body[0].kind else {
        panic!("let annotation");
    };
    assert_eq!(ty.qualifier.as_ref().unwrap().name, "arithmetic");
    assert_eq!(ty.name.name, "Point");
    let StmtKind::Match { arms, .. } = &body[1].kind else {
        panic!("match statement");
    };
    assert_eq!(arms[0].module.as_ref().unwrap().name, "arithmetic");
    assert_eq!(arms[0].enum_name.name, "Color");
    assert_eq!(arms[0].variant.name, "Red");
    let function = &module.functions[0];
    assert_eq!(
        function.type_param_bounds[0][0]
            .qualifier
            .as_ref()
            .unwrap()
            .name,
        "arithmetic"
    );
    assert_eq!(function.params[0].ty.name.name, "Point");
}

#[test]
fn parses_trait_implementation_blocks() {
    let module = parse_ok(concat!(
        "trait Shape:\n",
        "    fn area(self) -> int\n",
        "struct Circle:\n",
        "    radius: int\n",
        "impl Shape for Circle:\n",
        "    fn area(self) -> int:\n",
        "        return self.radius * self.radius\n",
        "impl[T] Shape for Box[T]:\n",
        "    fn area(self) -> int:\n",
        "        return 1\n",
    ));
    assert_eq!(module.impls.len(), 2);
    assert_eq!(module.impls[0].trait_ref.name.name, "Shape");
    assert_eq!(module.impls[0].target.name.name, "Circle");
    assert_eq!(module.impls[0].methods.len(), 1);
    assert!(module.impls[0].methods[0].receiver.is_some());
    assert_eq!(module.impls[1].type_params[0].name, "T");
    assert_eq!(module.impls[1].target.name.name, "Box");
    assert_eq!(module.impls[1].target.type_args.as_ref().unwrap().len(), 1);
}

#[test]
fn parses_type_parameter_bounds() {
    let module = parse_ok(concat!(
        "struct Sorted[T: Ordered]:\n    values: T\n",
        "enum Pair[T: Shape + Named]:\n    Both(T)\n",
        "trait Convert[T: Shape]:\n    fn get(self) -> T\n",
        "fn draw[T: Shape + Named](x: T) -> int:\n    return 1\n",
        "impl[T: Shape] Convert[T] for Box[T]:\n",
        "    fn get(self) -> T:\n        return self.value\n",
    ));
    assert_eq!(module.structs[0].type_param_bounds[0].len(), 1);
    assert_eq!(module.enums[0].type_param_bounds[0].len(), 2);
    assert_eq!(module.traits[0].type_param_bounds[0][0].name.name, "Shape");
    assert_eq!(module.functions[0].type_param_bounds[0].len(), 2);
    assert_eq!(module.impls[0].type_param_bounds[0][0].name.name, "Shape");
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
