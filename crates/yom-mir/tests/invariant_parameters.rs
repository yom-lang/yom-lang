//! ADR-028 MIR tests: invariant-bearing values are checked at callee entry
//! (after receiver invariants and before `requires`), on the shared exit
//! path for `mut` parameters, and before returning an invalid copied value.
//!
//! The checks reuse the ordinary structure-invariant lowering
//! (`emit_struct_invariants`): one `InvariantFailed` trap block per
//! invariant per checked value. Struct fields and fixed-array elements are
//! traversed recursively; enum payload stores are checked when constructed.

mod common;

use common::lower_source;
use yom_mir::{MirFunction, MirModule, TerminatorKind, TrapKind};
use yom_source::SourceSpan;

fn find_function<'a>(module: &'a MirModule, name: &str) -> &'a MirFunction {
    module
        .functions
        .iter()
        .find(|function| function.name == name)
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

/// Block indices whose terminator traps with `kind`, in block order.
fn trap_blocks(function: &MirFunction, kind: TrapKind) -> Vec<usize> {
    trap_blocks_with_spans(function, kind)
        .into_iter()
        .map(|(index, _)| index)
        .collect()
}

/// Block indices and terminator spans whose terminator traps with `kind`.
fn trap_blocks_with_spans(function: &MirFunction, kind: TrapKind) -> Vec<(usize, SourceSpan)> {
    function
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match block.terminator.kind {
            TerminatorKind::Trap { kind: found }
            | TerminatorKind::ContractTrap { kind: found, .. }
                if found == kind =>
            {
                Some((index, block.terminator.span))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn read_parameter_invariant_precedes_requires_and_body() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "fn inspect(item: Item):\n",
        "    requires item.quantity >= 0\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let inspect = find_function(&module, "inspect");
    let invariant = trap_blocks(inspect, TrapKind::InvariantFailed);
    let precondition = trap_blocks(inspect, TrapKind::PreconditionFailed);
    assert_eq!(invariant.len(), 1, "one parameter invariant check");
    assert_eq!(precondition.len(), 1);
    assert!(
        invariant[0] < precondition[0],
        "parameter invariant must precede the precondition check"
    );
}

#[test]
fn multiple_invariants_check_in_declaration_order() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "    invariant self.quantity < 100\n",
        "\n",
        "fn inspect(item: Item):\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let inspect = find_function(&module, "inspect");
    let traps = trap_blocks_with_spans(inspect, TrapKind::InvariantFailed);
    assert_eq!(traps.len(), 2);
    assert!(traps[0].0 < traps[1].0);
    assert_eq!(
        &source[traps[0].1.start()..traps[0].1.end()],
        "invariant self.quantity >= 0"
    );
    assert_eq!(
        &source[traps[1].1.start()..traps[1].1.end()],
        "invariant self.quantity < 100"
    );
}

#[test]
fn multiple_parameters_check_in_source_order() {
    let source = concat!(
        "struct Alpha:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "struct Beta:\n",
        "    y: int\n",
        "    invariant self.y >= 10\n",
        "\n",
        "fn combine(first: Alpha, second: Beta):\n",
        "    print(first.x + second.y)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let combine = find_function(&module, "combine");
    let traps = trap_blocks_with_spans(combine, TrapKind::InvariantFailed);
    assert_eq!(traps.len(), 2);
    assert!(traps[0].0 < traps[1].0);
    assert_eq!(
        &source[traps[0].1.start()..traps[0].1.end()],
        "invariant self.x >= 0"
    );
    assert_eq!(
        &source[traps[1].1.start()..traps[1].1.end()],
        "invariant self.y >= 10"
    );
}

#[test]
fn method_receiver_then_parameter_then_exit_checks() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn merge(mut self, other: Item):\n",
        "        requires self.quantity >= 0\n",
        "        self.quantity += other.quantity\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let merge = find_function(&module, "Item.merge");
    let invariant = trap_blocks(merge, TrapKind::InvariantFailed);
    let precondition = trap_blocks(merge, TrapKind::PreconditionFailed);
    assert_eq!(
        invariant.len(),
        3,
        "receiver entry, parameter entry and receiver exit"
    );
    assert_eq!(precondition.len(), 1);
    assert!(
        invariant[0] < invariant[1],
        "receiver entry precedes the parameter entry check"
    );
    assert!(
        invariant[1] < precondition[0],
        "parameter entry precedes the precondition check"
    );
}

#[test]
fn nested_struct_and_fixed_array_parameters_emit_recursive_checks() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "struct Wrapper:\n",
        "    item: Item\n",
        "\n",
        "fn observe_wrapper(w: Wrapper):\n",
        "    print(w.item.quantity)\n",
        "\n",
        "fn observe_array(items: [Item; 2]):\n",
        "    print(items[0].quantity)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let wrapper = find_function(&module, "observe_wrapper");
    let wrapper_traps = trap_blocks_with_spans(wrapper, TrapKind::InvariantFailed);
    assert_eq!(wrapper_traps.len(), 1);
    assert_eq!(
        &source[wrapper_traps[0].1.start()..wrapper_traps[0].1.end()],
        "invariant self.quantity >= 0"
    );

    let array = find_function(&module, "observe_array");
    let array_traps = trap_blocks_with_spans(array, TrapKind::InvariantFailed);
    assert_eq!(array_traps.len(), 1);
    assert_eq!(
        &source[array_traps[0].1.start()..array_traps[0].1.end()],
        "invariant self.quantity >= 0"
    );
}

#[test]
fn mut_parameter_is_rechecked_on_exit() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn swap(mut self, mut other: Item):\n",
        "        self.quantity = -5\n",
        "        other = self\n",
        "        self.quantity = 20\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let swap = find_function(&module, "Item.swap");
    // Receiver entry, parameter entry, receiver exit and parameter exit.
    assert_eq!(trap_blocks(swap, TrapKind::InvariantFailed).len(), 4);
}

#[test]
fn method_return_value_is_checked_when_owner_has_invariants() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self) -> Wrapper:\n",
        "        self.quantity = -5\n",
        "        let w = Wrapper { item: self }\n",
        "        self.quantity = 20\n",
        "        return w\n",
        "\n",
        "struct Wrapper:\n",
        "    item: Item\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let leak = find_function(&module, "Item.leak");
    // Receiver entry, receiver exit and the return-value check.
    assert_eq!(trap_blocks(leak, TrapKind::InvariantFailed).len(), 3);
}

#[test]
fn enum_payload_store_checks_invariant_bearing_payload() {
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self):\n",
        "        self.quantity = -5\n",
        "        let o = Option.Some(self)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let leak = find_function(&module, "Item.leak");
    // Receiver entry, the Option.Some payload check, receiver exit.
    assert_eq!(trap_blocks(leak, TrapKind::InvariantFailed).len(), 3);
}

#[test]
fn destruction_hook_receiver_is_still_exempt_while_other_functions_check() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn close(mut self):\n",
        "        self.id = 0\n",
        "\n",
        "fn audit(ticket: Ticket):\n",
        "    print(ticket.id)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let close = find_function(&module, "Ticket.close");
    assert!(trap_blocks(close, TrapKind::InvariantFailed).is_empty());
    let audit = find_function(&module, "audit");
    assert_eq!(trap_blocks(audit, TrapKind::InvariantFailed).len(), 1);
}

#[test]
fn struct_without_invariants_adds_no_parameter_check() {
    let source = concat!(
        "struct Plain:\n",
        "    value: int\n",
        "\n",
        "fn observe(plain: Plain):\n",
        "    print(plain.value)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let observe = find_function(&module, "observe");
    assert!(trap_blocks(observe, TrapKind::InvariantFailed).is_empty());
}
