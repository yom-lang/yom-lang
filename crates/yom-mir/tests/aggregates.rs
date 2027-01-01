mod common;

use yom_mir::verify_module;
use yom_types::Type;

#[test]
fn aggregate_identity_same_layout() {
    let original = common::lower_source(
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
    verify_module(&field_swap).expect("legacy verifier accepts Holder.inner: B");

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
    verify_module(&payload_swap).expect("legacy verifier accepts Choice.Item(B)");
}
