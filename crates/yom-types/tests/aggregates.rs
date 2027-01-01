//! Checker projection of ordinary aggregate declarations and their nominal types.

use std::collections::HashMap;

use yom_source::{SourceFile, SourceId};
use yom_types::{
    ArrayElement, CanonicalType, OsEnum, Primitive, Type, TypeInfo, check_module,
    check_module_with_external_canonical,
};

fn check(source: &str, external: &[CanonicalType]) -> TypeInfo {
    let file = SourceFile::new(SourceId::from_index(0), "aggregates.yom", source);
    let lexed = yom_lexer::lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = yom_parser::parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = yom_resolve::resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = if external.is_empty() {
        check_module(&parsed.module, &resolved.resolution)
    } else {
        let requests: Vec<_> = external
            .iter()
            .map(|key| (key.clone(), parsed.module.span))
            .collect();
        check_module_with_external_canonical(
            &parsed.module,
            &resolved.resolution,
            &HashMap::new(),
            &requests,
        )
    };
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    checked.info
}

#[test]
fn source_result_bindings_use_provenance_and_checked_order() {
    let user = check("enum Result:\n    Ok(int)\n    Err(int)\n", &[]);
    assert_eq!(user.result_bindings().count(), 0);
    assert_eq!(user.declared_enums().count(), 1);

    let info = check(
        "struct A:\n    n: int\nstruct B:\n    n: int\nfn probe(x: Result[Result[A, B], Result[B, A]]) -> int:\n    return 1\n",
        &[],
    );
    let a = Type::Struct(info.struct_by_name("A").unwrap().symbol);
    let b = Type::Struct(info.struct_by_name("B").unwrap().symbol);
    let symbols: Vec<_> = info.enums().iter().map(|e| e.symbol).collect();
    assert_eq!(symbols.len(), 3);
    assert_eq!(
        info.result_bindings().collect::<Vec<_>>(),
        [
            (symbols[0], a, b),
            (symbols[1], b, a),
            (symbols[2], Type::Enum(symbols[0]), Type::Enum(symbols[1])),
        ]
    );
}

#[test]
fn source_result_materialized_unit_success() {
    let key = CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::Void)),
        Box::new(CanonicalType::JsonError),
    );
    let info = check("enum Result:\n    Done\n", std::slice::from_ref(&key));
    let rows: Vec<_> = info.result_bindings().collect();
    assert_eq!(rows.len(), 1);
    let (symbol, ok, err) = rows[0];
    assert_eq!(ok, Type::void());
    assert_eq!(info.canonical_type_of(err), Some(CanonicalType::JsonError));
    assert_eq!(info.canonical_type_of(Type::Enum(symbol)), Some(key));
    let unit = info.enum_by_symbol(symbol).unwrap();
    assert!(unit.variants[0].payload.is_empty());
}

#[test]
fn declared_aggregates_preserve_order_and_nominal_references() {
    let info = check(
        "pub struct A:
    value: int
struct B:
    value: int
struct Holder:
    inner: A
    items: [A; 2]
pub enum Choice:
    Empty
    Item(A)
enum Option:
    Empty
enum Result:
    Done
",
        &[],
    );
    let structs: Vec<_> = info.declared_structs().collect();
    assert!(
        structs
            .iter()
            .map(|s| s.name.as_str())
            .eq(["A", "B", "Holder"])
    );
    let a = structs[0].symbol;
    assert_ne!(a, structs[1].symbol);
    let fields = &structs[2].fields;
    assert_eq!(fields[0].name, "inner");
    assert_eq!(fields[0].ty, Type::Struct(a));
    assert_eq!(fields[1].name, "items");
    assert_eq!(
        fields[1].ty,
        Type::Array {
            element: ArrayElement::Struct(a),
            length: 2,
        }
    );
    let enums: Vec<_> = info.declared_enums().collect();
    assert!(
        enums
            .iter()
            .map(|e| e.name.as_str())
            .eq(["Choice", "Option", "Result"])
    );
    let variants = &enums[0].variants;
    assert_eq!(variants[0].name, "Empty");
    assert_eq!(variants[1].name, "Item");
    assert_eq!(variants[1].payload[0].ty, Type::Struct(a));
}

#[test]
fn exclude_resources_collections_and_user_specializations() {
    let info = check(
        "resource Ticket:
    id: int
    fn close(mut self):
        self.id = 0
struct Box[T]:
    value: T
enum Maybe[T]:
    Empty
    Item(T)
fn probe(x: Box[int], xs: List[int], y: Maybe[int]) -> int:
    return 0
",
        &[],
    );
    assert!(info.structs().iter().any(|s| s.close_symbol.is_some()));
    assert!(info.structs().iter().any(|s| s.collection.is_some()));
    assert!(info.structs().iter().any(|s| s.template.is_some()));
    assert!(info.enums().iter().any(|e| e.template.is_some()));
    assert_eq!(info.declared_structs().count(), 0);
    assert_eq!(info.declared_enums().count(), 0);
}

#[test]
fn exclude_builtin_enums_at_both_checker_exits() {
    let int = CanonicalType::Primitive(Primitive::Int);
    let keys = [
        CanonicalType::Option(Box::new(int.clone())),
        CanonicalType::Result(
            Box::new(int),
            Box::new(CanonicalType::Nominal(
                yom_types::CompilerNominal::InputError,
            )),
        ),
        CanonicalType::Nominal(yom_types::CompilerNominal::InputError),
        CanonicalType::JsonError,
        CanonicalType::Os(OsEnum::FileError),
    ];
    let base = "enum Color:\n    Red\n";
    let local = format!(
        "{base}fn probe(a: Option[int], b: Result[int, InputError], c: JsonError, d: FileError) -> int:\n    return 0\n"
    );
    for info in [check(&local, &[]), check(base, &keys)] {
        for key in &keys {
            assert!(
                info.enums().iter().any(|e| {
                    info.canonical_type_of(Type::Enum(e.symbol)).as_ref() == Some(key)
                })
            );
        }
        assert!(info.declared_enums().map(|e| e.name.as_str()).eq(["Color"]));
    }
}
