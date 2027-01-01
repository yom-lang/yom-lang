//! MIR verification of ordinary aggregate declarations against checker facts.

use std::slice::from_ref;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::{
    AggregateFacts, AggregateRow, CollectionFacts, ForeignGrants, MirModule, VerifiedMir,
    verify_module, verify_module_with_aggregate_facts,
};
use yom_resolve::SymbolId;
use yom_source::{SourceFile, SourceId};
use yom_types::{ArrayElement, Type, TypeInfo};

fn lower(source: &str) -> (MirModule, TypeInfo) {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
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
    let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    (yom_mir::lower_module(&hir).unwrap(), checked.info)
}

fn verify(module: &MirModule, facts: &AggregateFacts) -> Result<VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_aggregate_facts(
        module,
        None,
        &ForeignGrants::default(),
        &CollectionFacts::default(),
        facts,
    )
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(DiagnosticCode::INVALID_MIR, message)
}

fn mismatch(kind: &str, symbol: SymbolId, name: &str) -> Diagnostic {
    invalid(format!(
        "internal compiler error: invalid MIR: aggregate identity mismatch for {kind} symbol {symbol} (`{name}`)"
    ))
}

#[test]
fn direct_signature_same_layout() {
    let (original, _) = lower(
        "struct A:
    value: int
struct B:
    value: int
fn inspect(x: A) -> int:
    return 7
",
    );
    let a = &original.structs[0];
    let b = &original.structs[1];
    assert_ne!(a.symbol, b.symbol);
    assert_eq!(a.layout, b.layout);
    verify_module(&original).unwrap();

    // Neither a caller nor the body constrains the unused parameter.
    let mut changed = original.clone();
    let inspect = &mut changed.functions[0];
    let x = &mut inspect.locals[inspect.params[0].index()];
    assert_eq!(x.ty, Type::Struct(a.symbol));
    x.ty = Type::Struct(b.symbol);
    verify_module(&changed).expect("a same-layout substitution is structurally legal");
}

#[test]
fn source_result_unused_shells_bind_both_nominal_slots() {
    let (mut original, info) = lower(
        "struct A:
    value: int
struct B:
    value: int
fn probe(x: Result[A, B], y: Result[void, int]) -> int:
    return 1
",
    );
    // Leave no use sites that might independently constrain the two shells.
    original.functions.clear();
    let rows = AggregateRow::from_results(&info);
    assert_eq!(rows.len(), 2);
    let facts = AggregateFacts::from_rows(rows.iter().chain(&rows).cloned());
    verify(&original, &facts).unwrap();
    let result = &original.enums[0];
    let unit = &original.enums[1];
    let a = &original.structs[0];
    let b = &original.structs[1];
    assert_ne!(a.symbol, b.symbol);
    assert_eq!(a.layout, b.layout);
    assert!(unit.variants[0].payload.is_empty());
    let error = mismatch("enum", result.symbol, "Result");
    for (slot, replacement) in [(0, b.symbol), (1, a.symbol)] {
        let mut changed = original.clone();
        changed.enums[0].variants[slot].payload[0].ty = Type::Struct(replacement);
        verify_module(&changed).expect("a same-layout substitution is structurally legal");
        assert_eq!(verify(&changed, &facts).unwrap_err(), from_ref(&error));
    }

    let mut changed = original.clone();
    changed.enums[0].name = "different display metadata".into();
    verify(&changed, &facts).unwrap();
    changed.enums[0].variants[1].discriminant = 7;
    assert_eq!(verify(&changed, &facts).unwrap_err(), from_ref(&error));
    let mut missing = original.clone();
    missing.enums.pop();
    verify_module(&missing).unwrap();
    assert_eq!(
        verify(&missing, &facts).unwrap_err(),
        [mismatch("enum", unit.symbol, "Result")]
    );

    let mut duplicate = original.clone();
    duplicate.enums.push(result.clone());
    let mut expected = verify_module(&duplicate).unwrap_err();
    expected.push(error);
    assert_eq!(verify(&duplicate, &facts).unwrap_err(), expected);
    let mut conflict = rows[1].clone();
    conflict.remap(&|_| result.symbol, &|_| {});
    let invalid_facts = AggregateFacts::from_rows([rows[0].clone(), conflict, rows[0].clone()]);
    assert_eq!(
        verify(&original, &invalid_facts).unwrap_err(),
        [invalid("conflicting aggregate identity facts")]
    );
}

#[test]
fn source_result_nested_slots_and_user_enum() {
    let (_, user) = lower("enum Result:\n    Ok(int)\n    Err(int)\n");
    assert!(AggregateRow::from_results(&user).is_empty());
    let (mut module, info) =
        lower("fn probe(x: Result[Result[int, bool], Result[bool, int]]) -> int:\n    return 1\n");
    let facts = AggregateFacts::from_rows(AggregateRow::from_results(&info));
    verify(&module, &facts).unwrap();
    let outer = &mut module.enums[2];
    let symbol = outer.symbol;
    outer.variants[0].payload[0].ty = outer.variants[1].payload[0].ty;
    assert!(
        verify(&module, &facts)
            .unwrap_err()
            .contains(&mismatch("enum", symbol, "Result"))
    );
}

#[test]
fn aggregate_identity_same_layout() {
    let (original, info) = lower(
        "struct A:
    value: int

struct B:
    value: int

struct Holder:
    inner: A

enum Choice:
    Empty
    Item(A)
",
    );
    verify_module(&original).expect("original declarations verify");
    let facts = AggregateFacts::from_checked(&info);
    verify(&original, &facts).expect("original declarations match checker facts");

    let lookup = |name: &str| original.structs.iter().find(|s| s.name == name).unwrap();
    let a = lookup("A");
    let b = lookup("B");
    assert_ne!(a.symbol, b.symbol);
    assert_eq!(a.layout, b.layout);

    // Structural verification alone cannot distinguish these nominal substitutions.
    let mut field_swap = original.clone();
    let holder = field_swap
        .structs
        .iter_mut()
        .find(|s| s.name == "Holder")
        .unwrap();
    let inner = &mut holder.fields[0];
    assert_eq!(inner.name, "inner");
    assert_eq!(inner.ty, Type::Struct(a.symbol));
    inner.ty = Type::Struct(b.symbol);
    let field_error = mismatch("struct", holder.symbol, "Holder");
    verify_module(&field_swap).expect("legacy verifier accepts Holder.inner: B");
    assert_eq!(verify(&field_swap, &facts).unwrap_err(), [field_error]);

    let mut payload_swap = original.clone();
    let choice = payload_swap
        .enums
        .iter_mut()
        .find(|e| e.name == "Choice")
        .unwrap();
    let item = &mut choice.variants[1];
    assert_eq!(item.name, "Item");
    assert_eq!(item.payload[0].ty, Type::Struct(a.symbol));
    item.payload[0].ty = Type::Struct(b.symbol);
    let payload_error = mismatch("enum", choice.symbol, "Choice");
    verify_module(&payload_swap).expect("legacy verifier accepts Choice.Item(B)");
    assert_eq!(verify(&payload_swap, &facts).unwrap_err(), [payload_error]);
}

#[test]
fn logical_members_are_ordered_and_include_nested_symbols() {
    let (original, info) = lower(
        "struct A:
    value: int
struct B:
    value: int
struct Holder:
    first: A
    second: B
    items: [A; 2]
enum Choice:
    Empty
    Pair(A, B)
",
    );
    let facts = AggregateFacts::from_checked(&info);
    verify(&original, &facts).unwrap();
    let holder = &original.structs[2];
    let choice = &original.enums[0];
    let field_error = mismatch("struct", holder.symbol, "Holder");
    let enum_error = mismatch("enum", choice.symbol, "Choice");
    let mut array = original.clone();
    let Type::Array { element, .. } = &mut array.structs[2].fields[2].ty else {
        panic!("expected array");
    };
    assert_eq!(*element, ArrayElement::Struct(original.structs[0].symbol));
    *element = ArrayElement::Struct(original.structs[1].symbol);
    assert_eq!(verify(&array, &facts).unwrap_err(), from_ref(&field_error));

    let mut renamed = original.clone();
    renamed.structs[2].fields[0].name = "other".into();
    assert_eq!(
        verify(&renamed, &facts).unwrap_err(),
        from_ref(&field_error)
    );
    let mut reordered = original.clone();
    let fields = &mut reordered.structs[2].fields;
    fields.swap(0, 1);
    fields[0].offset = holder.fields[0].offset;
    fields[1].offset = holder.fields[1].offset;
    assert_eq!(verify(&reordered, &facts).unwrap_err(), [field_error]);

    let changes: [fn(&mut yom_mir::MirEnum); 4] = [
        |e| e.variants[0].name = "Other".into(),
        |e| e.variants.swap(0, 1),
        |e| e.variants[1].discriminant = 9,
        |e| {
            let [a, b] = e.variants[1].payload.as_mut_slice() else {
                panic!("expected pair");
            };
            std::mem::swap(&mut a.ty, &mut b.ty);
        },
    ];
    for change in changes {
        let mut changed = original.clone();
        change(&mut changed.enums[0]);
        assert_eq!(verify(&changed, &facts).unwrap_err(), from_ref(&enum_error));
    }
}

#[test]
fn bound_rows_must_be_unique_present_and_of_the_expected_kind() {
    let (original, info) = lower("struct A:\n    value: int\nenum E:\n    Empty\n");
    let mut rows = AggregateRow::from_checked(&info);
    rows.reverse();
    rows.extend(rows.clone());
    let facts = AggregateFacts::from_rows(rows);
    verify(&original, &facts).unwrap();
    let a = original.structs[0].symbol;
    let e = original.enums[0].symbol;
    let a_error = mismatch("struct", a, "A");
    let e_error = mismatch("enum", e, "E");
    let mut missing = original.clone();
    missing.structs.clear();
    assert_eq!(verify(&missing, &facts).unwrap_err(), from_ref(&a_error));

    let mut duplicate = original.clone();
    duplicate.structs.push(original.structs[0].clone());
    assert_eq!(
        verify(&duplicate, &facts).unwrap_err(),
        [
            invalid(format!(
                "internal compiler error: invalid MIR: duplicate struct symbol {a} (`A`)"
            )),
            a_error.clone(),
        ]
    );
    let mut mixed = original.clone();
    mixed.enums[0].symbol = a;
    let mut swapped = original.clone();
    swapped.enums[0].symbol = a;
    swapped.structs[0].symbol = e;
    let mut names = original.clone();
    names.enums[0].name = "A".into();
    names.structs[0].name = "E".into();
    let mut multiple = names.clone();
    multiple.structs[0].fields[0].name = "renamed".into();
    for module in [mixed, swapped, names, multiple] {
        assert_eq!(
            verify(&module, &facts).unwrap_err(),
            [e_error.clone(), a_error.clone()]
        );
    }
}

#[test]
fn conflicts_are_sticky_across_kinds_and_precede_traversal() {
    let (mut module, info) = lower("struct A:\n    value: int\n");
    let symbol = module.structs[0].symbol;
    let row = AggregateRow::from_checked(&info).pop().unwrap();
    let duplicate = AggregateFacts::from_rows([row.clone(), row.clone()]);
    verify(&module, &duplicate).unwrap();
    module.structs[0].layout.align = 0;
    assert!(verify_module(&module).is_err());
    let collections =
        CollectionFacts::from_pairs([(symbol, Type::int()), (symbol, Type::Struct(symbol))], []);
    for source in ["struct A:\n    other: int\n", "enum A:\n    Empty\n"] {
        let (_, other) = lower(&format!("struct Prefix:\n    x: int\n{source}"));
        let mut different = AggregateRow::from_checked(&other).pop().unwrap();
        different.remap(
            &|local| {
                assert_ne!(local, symbol);
                symbol
            },
            &|_| {},
        );
        for rows in [
            vec![row.clone(), different.clone(), row.clone()],
            vec![different, row.clone()],
        ] {
            let facts = AggregateFacts::from_rows(rows);
            assert_eq!(
                verify(&module, &facts).unwrap_err(),
                [invalid("conflicting aggregate identity facts")]
            );
            let errors = verify_module_with_aggregate_facts(
                &module,
                None,
                &ForeignGrants::default(),
                &collections,
                &facts,
            )
            .unwrap_err();
            assert_eq!(errors, [invalid("conflicting collection identity facts")]);
        }
    }
}

#[test]
fn structural_diagnostics_are_preserved() {
    let (original, info) = lower("struct A:\n    value: int\n");
    let facts = AggregateFacts::from_checked(&info);
    let changes: [fn(&mut yom_mir::MirStruct); 4] = [
        |s| s.fields[0].offset += 1,
        |s| s.layout.size += 8,
        |s| s.layout.align *= 2,
        |s| s.copyable = !s.copyable,
    ];
    for change in changes {
        let mut module = original.clone();
        change(&mut module.structs[0]);
        let expected = verify_module(&module).unwrap_err();
        assert!(!expected.is_empty());
        assert_eq!(verify(&module, &facts).unwrap_err(), expected);
    }
}

#[test]
fn unbound_declarations_keep_structural_checks_only() {
    let (module, info) = lower(
        "resource Ticket:
    id: int
    fn close(mut self):
        self.id = 0
struct Box[T]:
    value: T
struct Holder:
    value: int
fn probe(x: Box[int], xs: List[int], y: Option[int]) -> int:
    return 0
",
    );
    assert!(module.structs.iter().any(|s| s.destruction_hook.is_some()));
    assert!(module.structs.iter().any(|s| s.collection.is_some()));
    let instance = info
        .structs()
        .iter()
        .find(|s| s.template.is_some())
        .unwrap();
    assert!(module.structs.iter().any(|s| s.symbol == instance.symbol));
    assert!(!module.enums.is_empty());
    assert_eq!(AggregateRow::from_checked(&info).len(), 1);
    let facts = AggregateFacts::from_checked(&info);
    verify(&module, &facts).unwrap();

    // Those same markers are not valid on the bound ordinary declaration.
    let symbol = info.struct_by_name("Holder").unwrap().symbol;
    for resource in [true, false] {
        let mut forged = module.clone();
        let holder = forged
            .structs
            .iter_mut()
            .find(|s| s.symbol == symbol)
            .unwrap();
        if resource {
            holder.destruction_hook = info.struct_by_name("Ticket").unwrap().close_symbol;
        } else {
            holder.collection = info.structs().iter().find_map(|s| s.collection.clone());
        }
        let mut expected = verify_module(&forged).unwrap_err();
        expected.push(mismatch("struct", symbol, "Holder"));
        assert_eq!(verify(&forged, &facts).unwrap_err(), expected);
    }
}
