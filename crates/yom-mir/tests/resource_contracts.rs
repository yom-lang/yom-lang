//! P3.17 MIR tests: resource invariant check placement (ADR-024
//! section B).
//!
//! The construction check branches immediately after the contiguous
//! initialization stores (or the zero-field allocation); ordinary
//! receiver entry checks precede preconditions and the shared exit
//! check follows postconditions; the verified destruction hook carries
//! no invariant traps. ADR-028 checks invariant-bearing parameters at
//! entry (including a `take` transfer), without an exit or construction
//! check for the transfer itself.

mod common;

use common::lower_source;
use yom_mir::{InstructionKind, MirFunction, MirModule, TerminatorKind, TrapKind};

fn find_function<'a>(module: &'a MirModule, name: &str) -> &'a MirFunction {
    module
        .functions
        .iter()
        .find(|function| function.name == name)
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

/// Block indices whose terminator traps with `kind`, in block order.
fn trap_blocks(function: &MirFunction, kind: TrapKind) -> Vec<usize> {
    function
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            matches!(
                block.terminator.kind,
                TerminatorKind::Trap { kind: found }
                    | TerminatorKind::ContractTrap { kind: found, .. } if found == kind
            )
        })
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn construction_check_branches_after_the_contiguous_stores() {
    let source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn renumber(mut self, next: int):\n",
        "        requires next > 0\n",
        "        ensures self.id == next\n",
        "        self.id = next\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "        self.id = 0\n",
        "\n",
        "fn keep(take t: Ticket) -> Ticket:\n",
        "    return t\n",
        "\n",
        "fn main():\n",
        "    var ticket = Ticket { id: 7 }\n",
        "    ticket.renumber(8)\n",
        "    print(ticket.id)\n",
    );
    let module = lower_source(source);
    let main = find_function(&module, "main");

    // Exactly one construction check in `main`.
    assert_eq!(trap_blocks(main, TrapKind::InvariantFailed).len(), 1);

    // In the allocation block, the initializing store(s) follow the
    // allocation contiguously and the block then branches on the
    // invariant predicate (fail edge traps, ok edge continues).
    let (block_index, alloc_at) = main
        .blocks
        .iter()
        .enumerate()
        .find_map(|(index, block)| {
            block
                .instructions
                .iter()
                .position(|instruction| {
                    matches!(instruction.kind, InstructionKind::StructAlloc { .. })
                })
                .map(|position| (index, position))
        })
        .expect("main allocates a Ticket");
    let block = &main.blocks[block_index];
    let alloc = &block.instructions[alloc_at];
    let InstructionKind::StructAlloc { dest, .. } = alloc.kind else {
        panic!("allocation instruction");
    };
    assert!(
        matches!(
            block.instructions[alloc_at + 1].kind,
            InstructionKind::FieldStore { object, .. } if object == dest
        ),
        "the initializing store must follow the allocation contiguously"
    );
    assert!(
        matches!(block.terminator.kind, TerminatorKind::Branch { .. }),
        "the construction block must branch on the invariant check"
    );

    // Ordinary receiver boundaries: entry before `requires`, exit
    // after `ensures` — one invariant trap block on each side.
    let renumber = find_function(&module, "Ticket.renumber");
    let invariant_traps = trap_blocks(renumber, TrapKind::InvariantFailed);
    let precondition_traps = trap_blocks(renumber, TrapKind::PreconditionFailed);
    let postcondition_traps = trap_blocks(renumber, TrapKind::PostconditionFailed);
    assert_eq!(invariant_traps.len(), 2, "entry and exit invariant checks");
    assert_eq!(precondition_traps.len(), 1);
    assert_eq!(postcondition_traps.len(), 1);
    assert!(
        invariant_traps[0] < precondition_traps[0],
        "the entry invariant block precedes the precondition block"
    );

    // The verified hook carries no invariant (or contract) checks:
    // destruction is excluded by identity, not by the `close` name.
    let close = find_function(&module, "Ticket.close");
    assert!(close.destruction_hook_for.is_some());
    assert!(trap_blocks(close, TrapKind::InvariantFailed).is_empty());
    assert!(trap_blocks(close, TrapKind::PreconditionFailed).is_empty());
    assert!(trap_blocks(close, TrapKind::PostconditionFailed).is_empty());

    // A plain transfer/return checks its take parameter once at entry
    // (ADR-028) and adds no exit or construction check.
    let keep = find_function(&module, "keep");
    assert_eq!(trap_blocks(keep, TrapKind::InvariantFailed).len(), 1);
    assert!(
        matches!(
            keep.blocks[0].terminator.kind,
            TerminatorKind::Branch { .. }
        ),
        "the take parameter check must branch in the entry block"
    );
}

#[test]
fn zero_field_construction_checks_immediately_after_allocation() {
    let source = concat!(
        "resource Empty:\n",
        "    invariant false\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(9)\n",
        "\n",
        "fn main():\n",
        "    let e = Empty {}\n",
        "    print(1)\n",
    );
    let module = lower_source(source);
    let main = find_function(&module, "main");
    assert_eq!(trap_blocks(main, TrapKind::InvariantFailed).len(), 1);

    let block =
        main.blocks
            .iter()
            .find(|block| {
                block.instructions.iter().any(|instruction| {
                    matches!(instruction.kind, InstructionKind::StructAlloc { .. })
                })
            })
            .expect("main allocates an Empty");
    assert!(
        !block
            .instructions
            .iter()
            .any(|instruction| matches!(instruction.kind, InstructionKind::FieldStore { .. })),
        "a zero-field resource has no initializing stores"
    );
    assert!(
        matches!(block.terminator.kind, TerminatorKind::Branch { .. }),
        "the allocation block branches on the invariant immediately"
    );
}
