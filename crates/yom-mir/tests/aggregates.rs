//! MIR verification of ordinary aggregate declarations against checker facts.

use std::slice::from_ref;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::{
    AggregateFacts, AggregateRow, CollectionFacts, ForeignGrants, LocalId, MirModule, ParamMode,
    SignatureFacts, SignatureRow, VerifiedMir, verify_module, verify_module_with_aggregate_facts,
    verify_module_with_signature_facts,
};
use yom_resolve::SymbolId;
use yom_source::{SourceFile, SourceId};
use yom_types::{ArrayElement, Type, TypeInfo};

fn lower(source: &str) -> (MirModule, TypeInfo) {
    let (module, info, _) = lower_bound(source);
    (module, info)
}

fn lower_bound(source: &str) -> (MirModule, TypeInfo, SignatureFacts) {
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
    let mut hir =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    let emitted = yom_hir::monomorphize(&mut hir).unwrap();
    assert_eq!(emitted, checked.info.generic_instances().len());
    let mut facts = SignatureFacts::from_rows(SignatureRow::from_checked(&checked.info));
    let module =
        yom_mir::lower_module_with_bindings(&hir, &checked.info.binding_types(), &mut facts)
            .unwrap();
    (module, checked.info, facts)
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

fn signed(module: &MirModule, facts: &SignatureFacts) -> Result<VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_signature_facts(
        module,
        None,
        &ForeignGrants::default(),
        &CollectionFacts::default(),
        &AggregateFacts::default(),
        facts,
    )
}

fn signature_error(symbol: SymbolId) -> Diagnostic {
    invalid(format!(
        "internal compiler error: invalid MIR: function signature mismatch for symbol {symbol}"
    ))
}

fn signatures(module: &MirModule, info: &TypeInfo) -> SignatureFacts {
    let facts = SignatureFacts::from_rows(SignatureRow::from_checked(info));
    signed(module, &facts).unwrap();
    facts
}

#[test]
fn g1_identity_unused_method_parameter() {
    let (mut module, info) = lower(
        "struct A:
    value: int
struct B:
    value: int
struct Holder:
    value: int
    fn inspect(self, x: A) -> int:
        return 7
",
    );
    verify_module(&module).unwrap();
    let facts = signatures(&module, &info);
    let a = &module.structs[0];
    let b = &module.structs[1];
    assert_ne!(a.symbol, b.symbol);
    assert_eq!(a.layout, b.layout);
    let [inspect] = module.functions.as_mut_slice() else {
        panic!("expected only Holder.inspect");
    };
    assert_eq!(inspect.params.len(), 2);
    let x = &mut inspect.locals[inspect.params[1].index()];
    assert_eq!(x.ty, Type::Struct(a.symbol));
    x.ty = Type::Struct(b.symbol);
    verify_module(&module).expect("structural checks cannot distinguish the unused formal");
    assert_eq!(
        signed(&module, &facts).unwrap_err(),
        [signature_error(module.functions[0].symbol.unwrap())]
    );
}

#[test]
fn g1_identity_method_modes_targets_and_hook() {
    let (module, info) = lower(
        "struct A:
    value: int
struct B:
    value: int
struct Holder:
    value: int
    fn update(mut self, a: A, mut b: A, take c: A) -> int:
        return 7
resource Ticket:
    id: int
    fn close(mut self):
        self.id = 0
",
    );
    let facts = signatures(&module, &info);
    assert!(info.function_signatures().is_empty());
    assert_eq!(info.method_signatures().len(), 2);
    let update = &module.functions[0];
    let error = signature_error(update.symbol.unwrap());
    for (index, mode) in [
        ParamMode::MutReceiver,
        ParamMode::Read,
        ParamMode::Mut,
        ParamMode::Take,
    ]
    .into_iter()
    .enumerate()
    {
        let mut changed = module.clone();
        let method = &mut changed.functions[0];
        let local = &mut method.locals[method.params[index].index()];
        assert_eq!(local.param_mode, mode);
        local.ty = Type::Struct(module.structs[1].symbol);
        verify_module(&changed).unwrap();
        assert_eq!(signed(&changed, &facts).unwrap_err(), from_ref(&error));
    }
    let mut changed = module.clone();
    changed.functions[0].return_type = Type::bool();
    assert!(signed(&changed, &facts).unwrap_err().contains(&error));
    for duplicate in [false, true] {
        let mut changed = module.clone();
        if duplicate {
            changed.functions.push(update.clone());
        } else {
            changed.functions.remove(0);
        }
        assert!(signed(&changed, &facts).unwrap_err().contains(&error));
    }
}

#[test]
fn g1_identity_same_named_implementations_are_distinct() {
    let (module, info) = lower(
        "struct A:
    value: int
trait First:
    fn read(self, n: int) -> int
trait Second:
    fn read(self, n: int) -> int
impl First for A:
    fn read(self, n: int) -> int:
        return 1
impl Second for A:
    fn read(self, n: int) -> int:
        return 2
",
    );
    let facts = signatures(&module, &info);
    assert_eq!(module.functions.len(), 2);
    assert_ne!(module.functions[0].symbol, module.functions[1].symbol);
    for i in 0..2 {
        let mut changed = module.clone();
        let f = &mut changed.functions[i];
        f.locals[f.params[1].index()].ty = Type::bool();
        let expected = signature_error(f.symbol.unwrap());
        verify_module(&changed).unwrap();
        assert_eq!(signed(&changed, &facts).unwrap_err(), [expected]);
    }
}

#[test]
fn g1_identity_phantom_order_and_coherent_local_substitution() {
    use yom_mir::InstructionKind;
    let (mut module, info, facts) = lower_bound(
        "struct A:
    value: int
struct B:
    value: int
struct Tag[X, Y]:
    n: int
fn probe():
    let first: Tag[A, B] = Tag { n: 1 }
    let second: Tag[B, A] = Tag { n: 2 }
    print(first.n + second.n)
",
    );
    signed(&module, &facts).unwrap();
    let a = module.structs[0].symbol;
    let b = module.structs[1].symbol;
    let ab = module.structs[2].symbol;
    let ba = module.structs[3].symbol;
    assert_ne!(ab, ba);
    assert_eq!(module.structs[2].layout, module.structs[3].layout);
    let (template, args) = info.application(ab).unwrap();
    assert_eq!(args, &[Type::Struct(a), Type::Struct(b)]);
    assert_eq!(
        info.application(ba),
        Some(&(*template, vec![Type::Struct(b), Type::Struct(a)]))
    );
    let origins = [(a, (0, 0)), (b, (0, 1)), (*template, (0, 2))]
        .into_iter()
        .collect();
    let rows = AggregateRow::from_source(&info, &origins);
    let aggregates = AggregateFacts::from_rows(rows.clone());
    verify(&module, &aggregates).unwrap();
    let mut conflict = rows.clone();
    for row in &mut conflict {
        row.remap(&|id| id, &|ty| {
            *ty = match *ty {
                Type::Struct(id) if id == a => Type::Struct(b),
                Type::Struct(id) if id == b => Type::Struct(a),
                other => other,
            }
        });
    }
    let invalid = AggregateFacts::from_rows(rows.into_iter().chain(conflict));
    assert_eq!(
        verify(&module, &invalid).unwrap_err()[0].code,
        DiagnosticCode::INVALID_MIR
    );
    let function = &mut module.functions[0];
    for local in &mut function.locals {
        if local.ty == Type::Struct(ab) {
            local.ty = Type::Struct(ba);
        }
    }
    for instruction in function.blocks.iter_mut().flat_map(|b| &mut b.instructions) {
        match &mut instruction.kind {
            InstructionKind::StructAlloc { struct_symbol, .. }
            | InstructionKind::FieldStore { struct_symbol, .. }
            | InstructionKind::FieldLoad { struct_symbol, .. }
                if *struct_symbol == ab =>
            {
                *struct_symbol = ba
            }
            _ => {}
        }
    }
    verify_module(&module).unwrap();
    verify(&module, &aggregates).unwrap();
    let errors = signed(&module, &facts).unwrap_err();
    assert_eq!(errors, [invalid_local()]);
}

fn invalid_local() -> Diagnostic {
    invalid("internal compiler error: invalid MIR: declared local identity mismatch")
}

#[test]
fn direct_signature_same_layout() {
    let (original, info) = lower(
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
    let facts = signatures(&original, &info);

    // Neither a caller nor the body constrains the unused parameter.
    let mut changed = original.clone();
    let inspect = &mut changed.functions[0];
    let x = &mut inspect.locals[inspect.params[0].index()];
    assert_eq!(x.ty, Type::Struct(a.symbol));
    x.ty = Type::Struct(b.symbol);
    verify_module(&changed).expect("a same-layout substitution is structurally legal");
    assert_eq!(
        signed(&changed, &facts).unwrap_err(),
        [signature_error(original.functions[0].symbol.unwrap())]
    );
}

#[test]
fn direct_signature_coherent_identity_and_result_substitution() {
    for (ty, other_ty) in [("A", "B"), ("Result[int, A]", "Result[int, B]")] {
        let (mut module, info) = lower(&format!(
            "struct A:
    value: int
struct B:
    value: int
fn identity(x: {ty}) -> {ty}:
    return x
fn other(x: {other_ty}) -> int:
    return 7
"
        ));
        let facts = signatures(&module, &info);
        let other = &module.functions[1];
        let replacement = other.locals[other.params[0].index()].ty;
        let identity = &mut module.functions[0];
        let original = identity.return_type;
        assert_ne!(original, replacement);
        assert_eq!(identity.locals[identity.params[0].index()].ty, original);
        if matches!(original, Type::Enum(_)) {
            assert_eq!(module.enums[0].layout, module.enums[1].layout);
        }
        identity.return_type = replacement;
        for local in &mut identity.locals {
            if local.ty == original {
                local.ty = replacement;
            }
        }
        let error = signature_error(identity.symbol.unwrap());
        verify_module(&module).unwrap();
        assert_eq!(signed(&module, &facts).unwrap_err(), [error]);
    }
}

#[test]
fn direct_signature_order_modes_and_repeated_rows() {
    let (mut module, info) = lower(
        "fn pair(x: int, y: bool) -> int:
    return 7
fn update(mut x: int, y: int) -> int:
    return 7
",
    );
    let rows = SignatureRow::from_checked(&info);
    let facts = SignatureFacts::from_rows(rows.iter().chain(&rows).cloned());
    signed(&module, &facts).unwrap();
    let first = signature_error(module.functions[0].symbol.unwrap());
    let second = signature_error(module.functions[1].symbol.unwrap());
    module.functions[0].params.swap(0, 1);
    let update = &mut module.functions[1];
    for (&id, mode) in update.params.iter().zip([ParamMode::Read, ParamMode::Mut]) {
        let local = &mut update.locals[id.index()];
        assert_ne!(local.param_mode, mode);
        local.param_mode = mode;
        local.mutable = mode.is_exclusive();
    }
    module.functions.reverse();
    verify_module(&module).unwrap();
    assert_eq!(signed(&module, &facts).unwrap_err(), [first, second]);
}

#[test]
fn direct_signature_missing_duplicate_and_malformed_parameter() {
    let (original, info) = lower("fn probe(x: int) -> int:\n    return 7\n");
    let facts = signatures(&original, &info);
    let error = signature_error(original.functions[0].symbol.unwrap());
    let mut missing = original.clone();
    missing.functions.clear();
    assert_eq!(signed(&missing, &facts).unwrap_err(), from_ref(&error));

    let mut duplicate = original.clone();
    duplicate.functions.push(original.functions[0].clone());
    let mut malformed = original.clone();
    malformed.functions[0].params[0] = LocalId::from_index(u32::MAX as usize);
    let mut unmarked = original.clone();
    let function = &mut unmarked.functions[0];
    function.locals[function.params[0].index()].is_param = false;
    for changed in [duplicate, malformed, unmarked] {
        let mut expected = verify_module(&changed).unwrap_err();
        expected.push(error.clone());
        assert_eq!(signed(&changed, &facts).unwrap_err(), expected);
    }
}

#[test]
fn direct_signature_conflicts_and_diagnostic_precedence() {
    let (mut module, info) = lower(
        "struct A:
    value: int
struct B:
    value: bool
fn first(x: int) -> int:
    return 7
fn second(x: bool) -> int:
    return 7
",
    );
    let symbol = module.functions[0].symbol.unwrap();
    let a = module.structs[0].symbol;
    let rows = SignatureRow::from_checked(&info);
    let mut different = rows[1].clone();
    different.remap(&|_| symbol, &|_| {});
    let mut aggregates = AggregateRow::from_checked(&info);
    aggregates[1].remap(&|_| a, &|_| {});
    let conflict = AggregateFacts::from_rows(aggregates);
    let collections = CollectionFacts::from_pairs([(a, Type::int()), (a, Type::bool())], []);
    module.structs[0].layout.align = 0;
    module.structs[0].fields[0].name = "renamed".into();
    module.functions[0].params.clear();
    let check = |collections: &CollectionFacts,
                 aggregates: &AggregateFacts,
                 signatures: &SignatureFacts| {
        verify_module_with_signature_facts(
            &module,
            None,
            &ForeignGrants::default(),
            collections,
            aggregates,
            signatures,
        )
        .unwrap_err()
    };
    let empty = CollectionFacts::default();
    let mut poisoned = rows[0].clone();
    poisoned.remap(&|id| id, &|ty| *ty = Type::Error);
    poisoned.remap(&|id| id, &|ty| *ty = Type::int());
    assert_eq!(
        signed(&module, &SignatureFacts::from_rows([poisoned])).unwrap_err(),
        [invalid("conflicting function signature facts")]
    );
    let mut expected = verify_module(&module).unwrap_err();
    expected.push(mismatch("struct", a, "A"));
    expected.push(signature_error(symbol));
    assert_eq!(
        check(
            &empty,
            &AggregateFacts::from_checked(&info),
            &SignatureFacts::from_rows(rows.clone()),
        ),
        expected
    );
    for pair in [
        [rows[0].clone(), different.clone()],
        [different, rows[0].clone()],
    ] {
        let facts = SignatureFacts::from_rows(pair.into_iter().chain(rows.clone()));
        assert_eq!(
            signed(&module, &facts).unwrap_err(),
            [invalid("conflicting function signature facts")]
        );
        assert_eq!(
            check(&empty, &conflict, &facts),
            [invalid("conflicting aggregate identity facts")]
        );
        assert_eq!(
            check(&collections, &conflict, &facts),
            [invalid("conflicting collection identity facts")]
        );
    }
}

#[test]
fn direct_signature_concrete_generic_targets() {
    let (module, info) = lower(
        "fn identity[T](x: T) -> T:
    return x
fn main():
    print(identity(7))
    print(identity(true))
",
    );
    let facts = signatures(&module, &info);
    let instances = info.generic_instances();
    assert_eq!(instances.len(), 2);
    assert_ne!(instances[0].target, instances[1].target);
    for ty in [Type::int(), Type::bool()] {
        assert!(instances.iter().any(|i| i.arguments == [ty]));
    }
    for instance in instances {
        let mut changed = module.clone();
        let identity = changed
            .functions
            .iter_mut()
            .find(|f| f.symbol == Some(instance.target))
            .unwrap();
        let original = identity.return_type;
        assert_eq!(original, instance.arguments[0]);
        let replacement = if original == Type::int() {
            Type::bool()
        } else {
            assert_eq!(original, Type::bool());
            Type::int()
        };
        identity.return_type = replacement;
        for local in &mut identity.locals {
            if local.ty == original {
                local.ty = replacement;
            }
        }
        let mut expected = verify_module(&changed).unwrap_err();
        expected.push(signature_error(instance.target));
        assert_eq!(signed(&changed, &facts).unwrap_err(), expected);
    }
}

#[test]
fn direct_signature_generic_receiver_once() {
    let (mut module, info) = lower(
        "trait Scored:
    fn score(self, bonus: int) -> int
struct Box[T]:
    value: T
impl[T] Scored for Box[T]:
    fn score(self, bonus: int) -> int:
        return bonus
fn main():
    let boxed = Box { value: 7 }
    print(boxed.score(3))
",
    );
    let facts = signatures(&module, &info);
    let [instance] = info.generic_instances() else {
        panic!("expected one concrete method");
    };
    assert!(instance.receiver.is_some());
    let method = module
        .functions
        .iter_mut()
        .find(|f| f.symbol == Some(instance.target))
        .unwrap();
    assert_eq!(method.params.len(), 2);
    let receiver = &mut method.locals[method.params[0].index()];
    assert!(matches!(receiver.ty, Type::Struct(_)));
    assert_eq!(receiver.param_mode, ParamMode::Read);
    receiver.param_mode = ParamMode::MutReceiver;
    receiver.mutable = true;
    let mut expected = verify_module(&module).err().unwrap_or_default();
    expected.push(signature_error(instance.target));
    assert_eq!(signed(&module, &facts).unwrap_err(), expected);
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
