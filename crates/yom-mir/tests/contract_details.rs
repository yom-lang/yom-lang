//! P3.33 MIR tests (ADR-025): the additive `ContractTrap`
//! terminator is produced only for eligible top-level integer
//! equalities, and the verifier rejects malformed detail MIR
//! (wrong kind, mismatched or non-integer operands, too many,
//! duplicate or invalidly labelled inputs, and operands that are
//! undefined, uninitialized or moved-from on the trap edge) with
//! `E9000` diagnostics before any `VerifiedMir` token exists.

mod common;

use common::lower_source;
use yom_mir::{
    ContractTrapInput, Instruction, InstructionKind, LocalId, MirLocal, MirModule, Operand,
    ParamMode, TerminatorKind, TrapKind, verify_module,
};
use yom_types::{Primitive, Type};

const SOURCE: &str = concat!(
    "fn f(amount: int, other: int) -> int:\n",
    "    requires amount == other\n",
    "    return amount\n",
    "\n",
    "fn main():\n",
    "    print(f(1, 2))\n",
);

fn base_module() -> MirModule {
    lower_source(SOURCE)
}

fn contract_trap_site(module: &MirModule) -> (usize, usize) {
    for (function_index, function) in module.functions.iter().enumerate() {
        for (block_index, block) in function.blocks.iter().enumerate() {
            if matches!(block.terminator.kind, TerminatorKind::ContractTrap { .. }) {
                return (function_index, block_index);
            }
        }
    }
    panic!("base module has no ContractTrap terminator");
}

fn with_trap<R>(
    module: &mut MirModule,
    mutate: impl FnOnce(
        &mut TrapKind,
        &mut Operand,
        &mut Operand,
        &mut Type,
        &mut Vec<ContractTrapInput>,
    ) -> R,
) -> R {
    let (function_index, block_index) = contract_trap_site(module);
    match &mut module.functions[function_index].blocks[block_index]
        .terminator
        .kind
    {
        TerminatorKind::ContractTrap {
            kind,
            left,
            right,
            operand_ty,
            inputs,
        } => mutate(kind, left, right, operand_ty, inputs),
        other => panic!("expected ContractTrap, got {other:?}"),
    }
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("malformed contract detail must reject");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| format!("{diagnostic:?}").contains(needle)),
        "expected a diagnostic containing {needle:?}, got {diagnostics:?}"
    );
}

fn count_terminators(module: &MirModule, contract_trap: bool) -> usize {
    let mut count = 0;
    for function in &module.functions {
        for block in &function.blocks {
            let is_contract_trap =
                matches!(block.terminator.kind, TerminatorKind::ContractTrap { .. });
            if is_contract_trap == contract_trap {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn eligible_equality_lowers_to_contract_trap_and_verifies() {
    let module = base_module();
    assert_eq!(count_terminators(&module, true), 1);
    verify_module(&module).expect("valid contract detail verifies");
}

#[test]
fn non_equality_and_non_integer_checks_keep_the_ordinary_trap() {
    for source in [
        // Range comparison: not an equality.
        concat!(
            "fn f(amount: int):\n",
            "    requires amount > 0\n",
            "    print(\"body\")\n\n",
            "fn main():\n    f(0)\n",
        ),
        // Inequality: not the eligible equality form.
        concat!(
            "fn f(amount: int):\n",
            "    requires amount != 30\n",
            "    print(\"body\")\n\n",
            "fn main():\n    f(30)\n",
        ),
        // Float equality: not an integer comparison.
        concat!(
            "fn f(x: float):\n",
            "    requires x == 1.5\n",
            "    print(\"body\")\n\n",
            "fn main():\n    f(2.5)\n",
        ),
        // Equality nested inside `and`: not top-level.
        concat!(
            "fn f(amount: int):\n",
            "    requires amount == 30 and amount > 0\n",
            "    print(\"body\")\n\n",
            "fn main():\n    f(0)\n",
        ),
    ] {
        let module = lower_source(source);
        assert_eq!(count_terminators(&module, true), 0, "{source}");
        verify_module(&module).expect("ordinary trap lowering verifies");
    }
}

#[test]
fn contract_trap_kind_must_be_precondition_or_postcondition() {
    for kind in [
        TrapKind::InvariantFailed,
        TrapKind::Overflow,
        TrapKind::AssertionFailed,
        TrapKind::BoundsCheck,
    ] {
        let mut module = base_module();
        with_trap(&mut module, |trap_kind, _, _, _, _| *trap_kind = kind);
        expect_invalid(&module, "only precondition or postcondition");
    }
}

#[test]
fn contract_trap_operands_must_match_one_integer_type() {
    // Non-integer comparison type.
    for operand_ty in [Type::bool(), Type::primitive(Primitive::Float)] {
        let mut module = base_module();
        with_trap(&mut module, |_, _, _, ty, _| *ty = operand_ty);
        expect_invalid(&module, "is not an integer type");
    }
    // Declared type disagrees with the preserved operand locals.
    let mut module = base_module();
    with_trap(&mut module, |_, _, _, ty, _| {
        *ty = Type::primitive(Primitive::U8)
    });
    expect_invalid(&module, "contract trap left operand");
    // Left/right carry different integer widths.
    let mut module = base_module();
    with_trap(&mut module, |_, _, right, _, _| {
        *right = Operand::Const(yom_mir::ConstValue::Uint(255));
    });
    expect_invalid(&module, "contract trap right operand");
}

#[test]
fn contract_trap_allows_at_most_four_inputs() {
    let mut module = base_module();
    with_trap(&mut module, |_, _, _, _, inputs| {
        let extra = inputs[0].clone();
        while inputs.len() < 5 {
            inputs.push(extra.clone());
        }
    });
    expect_invalid(&module, "at most 4");
}

#[test]
fn contract_trap_input_labels_must_be_valid_and_unique() {
    let mut module = base_module();
    with_trap(&mut module, |_, _, _, _, inputs| {
        inputs[1].label = inputs[0].label.clone();
    });
    expect_invalid(&module, "duplicate input label");

    let long_label = "x".repeat(129);
    for label in [
        "",
        "1abc",
        "a b",
        "a,b",
        "a\"b",
        "a\\b",
        "a-b",
        "old()",
        "old(a..b)",
        "old(a.)",
        "old(.a)",
        "old(a b)",
        "old(a",
        "café",
        long_label.as_str(),
    ] {
        let mut module = base_module();
        with_trap(&mut module, |_, _, _, _, inputs| {
            inputs[0].label = label.to_owned();
        });
        expect_invalid(&module, "is invalid");
    }
}

#[test]
fn contract_trap_input_types_must_be_matching_integers() {
    let mut module = base_module();
    with_trap(&mut module, |_, _, _, _, inputs| {
        inputs[0].ty = Type::bool();
    });
    expect_invalid(&module, "is not an integer type");

    let mut module = base_module();
    with_trap(&mut module, |_, _, _, _, inputs| {
        inputs[0].ty = Type::primitive(Primitive::U16);
    });
    expect_invalid(&module, "contract trap input operand");
}

#[test]
fn contract_trap_operands_must_be_available_on_the_edge() {
    // Undefined local.
    let mut module = base_module();
    with_trap(&mut module, |_, _, _, _, inputs| {
        inputs[0].operand = Operand::Local(LocalId::from_index(9999));
    });
    expect_invalid(&module, "undefined local");

    // Defined but never initialized on any path to the trap block.
    let mut module = base_module();
    let (function_index, _) = contract_trap_site(&module);
    let fresh = LocalId::from_index(module.functions[function_index].locals.len());
    module.functions[function_index].locals.push(MirLocal {
        ty: Type::int(),
        name: "$detail_unavailable".to_owned(),
        span: None,
        mutable: false,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    });
    with_trap(&mut module, |_, _, _, _, inputs| {
        inputs[0].operand = Operand::Local(fresh);
    });
    expect_invalid(&module, "uninitialized local");

    // Moved-from on the branch edge: consume the preserved input in
    // the predecessor block, so it is no longer live at the trap.
    let mut module = base_module();
    let (function_index, trap_block) = contract_trap_site(&module);
    let input_local = with_trap(&mut module, |_, _, _, _, inputs| match inputs[0].operand {
        Operand::Local(local) => local,
        Operand::Const(_) => panic!("detail inputs are preserved locals"),
    });
    let fresh = LocalId::from_index(module.functions[function_index].locals.len());
    module.functions[function_index].locals.push(MirLocal {
        ty: Type::int(),
        name: "$detail_moved_dest".to_owned(),
        span: None,
        mutable: false,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    });
    let span = module.functions[function_index].blocks[trap_block].span;
    let predecessor = module.functions[function_index]
        .blocks
        .iter()
        .position(|block| {
            matches!(
                &block.terminator.kind,
                TerminatorKind::Branch { else_block, .. }
                    if else_block.index() == trap_block
            )
        })
        .expect("branch into the contract trap block");
    module.functions[function_index].blocks[predecessor]
        .instructions
        .push(Instruction {
            kind: InstructionKind::Move {
                dest: fresh,
                source: input_local,
            },
            span,
        });
    expect_invalid(&module, "moved-from local");
}
