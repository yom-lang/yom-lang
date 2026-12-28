//! HIR -> MIR lowering tests: CFG structure, locals, terminators and calls.

mod common;

use common::{fixture, lower_source};
use yom_hir::CallTarget;
use yom_mir::{InstructionKind, MirFunction, Operand, TerminatorKind, TrapKind};
use yom_types::{ConstValue, Type};

fn find_function<'a>(module: &'a yom_mir::MirModule, name: &str) -> &'a MirFunction {
    module
        .functions
        .iter()
        .find(|function| function.name == name)
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

#[test]
fn lowers_all_valid_fixtures_and_verifies_their_shape() {
    for name in [
        "valid/arith_control.yom",
        "valid/factorial.yom",
        "valid/hello.yom",
        "valid/print_builtins.yom",
        "valid/tests.yom",
    ] {
        let module = lower_source(&fixture(name));
        assert!(!module.functions.is_empty(), "{name}");
        for function in &module.functions {
            assert!(!function.blocks.is_empty());
            assert!(function.symbol.is_some());
            for (index, param) in function.params.iter().enumerate() {
                assert_eq!(param.index(), index);
                assert!(function.locals[param.index()].is_param);
            }
        }
    }
}

#[test]
fn factorial_lowers_recursion_and_branches() {
    let module = lower_source(&fixture("valid/factorial.yom"));
    let factorial = find_function(&module, "factorial");
    assert_eq!(factorial.params.len(), 1);
    assert_eq!(factorial.return_type, Type::int());
    assert!(factorial.blocks.len() >= 4);

    // Entry block: comparison n <= 1 then branch.
    let entry = &factorial.blocks[0];
    assert!(entry.instructions.iter().any(|instruction| matches!(
        instruction.kind,
        InstructionKind::Binary {
            op: yom_mir::BinaryOp::Le,
            ..
        }
    )));
    let TerminatorKind::Branch {
        then_block,
        else_block,
        ..
    } = &entry.terminator.kind
    else {
        panic!("entry must branch on the base case");
    };
    assert_ne!(then_block, else_block);

    // The recursive call is a direct call with one argument, and the result
    // feeds a checked multiplication.
    let mut found_recursive_call = false;
    let mut found_mul = false;
    for block in &factorial.blocks {
        for instruction in &block.instructions {
            match &instruction.kind {
                InstructionKind::Call {
                    dest,
                    target: CallTarget::Function(symbol),
                    args,
                } => {
                    if *symbol == factorial.symbol.expect("symbol") {
                        found_recursive_call = true;
                        assert!(dest.is_some());
                        assert_eq!(args.len(), 1);
                        assert!(matches!(args[0], Operand::Local(_)));
                    }
                }
                InstructionKind::Binary {
                    op: yom_mir::BinaryOp::Mul,
                    operand_ty,
                    ..
                } => {
                    assert_eq!(*operand_ty, Type::int());
                    found_mul = true;
                }
                _ => {}
            }
        }
    }
    assert!(found_recursive_call);
    assert!(found_mul);
}

#[test]
fn print_and_loops_lower_to_calls_blocks_and_backedges() {
    let module = lower_source(&fixture("valid/hello.yom"));
    let main = find_function(&module, "main");
    let mut print_calls = 0;
    let mut backedges = 0;
    for block in &main.blocks {
        for instruction in &block.instructions {
            if let InstructionKind::Call {
                dest,
                target: CallTarget::Print,
                args,
            } = &instruction.kind
            {
                print_calls += 1;
                assert!(dest.is_none());
                assert_eq!(args.len(), 1);
            }
        }
        if let TerminatorKind::Goto { target } = &block.terminator.kind
            && target.index()
                <= main
                    .blocks
                    .iter()
                    .position(|b| std::ptr::eq(b, block))
                    .unwrap_or(0)
        {
            backedges += 1;
        }
    }
    assert_eq!(print_calls, 1);
    assert!(backedges >= 1, "while loop must create a backedge");
    assert!(
        main.locals.iter().any(|local| local.name == "name"
            && local.ty == Type::primitive(yom_types::Primitive::String))
    );
    assert!(
        main.locals
            .iter()
            .any(|local| local.name == "count" && local.mutable)
    );
}

#[test]
fn short_circuit_logic_lowers_to_branch_blocks_and_constants() {
    let source = concat!(
        "fn check(a: bool, b: bool) -> bool:\n",
        "    return a and b or b\n",
    );
    let module = lower_source(source);
    let function = find_function(&module, "check");
    assert!(function.blocks.len() >= 5);
    let branch_count = function
        .blocks
        .iter()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::Branch { .. }))
        .count();
    assert!(branch_count >= 2);
    let bool_constants: Vec<bool> = function
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter())
        .filter_map(|instruction| match &instruction.kind {
            InstructionKind::Const {
                value: ConstValue::Bool(value),
                ..
            } => Some(*value),
            _ => None,
        })
        .collect();
    assert!(bool_constants.contains(&false));
    assert!(bool_constants.contains(&true));
}

#[test]
fn assertions_lower_to_branch_and_trap_blocks() {
    let module = lower_source("fn main():\n    assert 1 == 1\n");
    let main = find_function(&module, "main");
    let trap_blocks: Vec<_> = main
        .blocks
        .iter()
        .filter(|block| {
            matches!(
                block.terminator.kind,
                TerminatorKind::Trap {
                    kind: TrapKind::AssertionFailed
                }
            )
        })
        .collect();
    assert_eq!(trap_blocks.len(), 1);
    assert!(
        main.blocks
            .iter()
            .any(|block| matches!(block.terminator.kind, TerminatorKind::Branch { .. }))
    );
    let ok_return = main.blocks.iter().any(|block| {
        matches!(
            block.terminator.kind,
            TerminatorKind::Return { value: None }
        )
    });
    assert!(ok_return);
}

#[test]
fn break_and_continue_lower_to_loop_exit_and_condition_edges() {
    let module = lower_source(&fixture("valid/arith_control.yom"));
    let main = find_function(&module, "main");
    let branches = main
        .blocks
        .iter()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::Branch { .. }))
        .count();
    // if/else branch + loop condition branch + two inner if branches.
    assert!(branches >= 4);
    let gotos = main
        .blocks
        .iter()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::Goto { .. }))
        .count();
    assert!(gotos >= 3);
    // The inc backedge, continue and break edges all target distinct blocks.
    let mut targets = std::collections::HashSet::new();
    for block in &main.blocks {
        if let TerminatorKind::Goto { target } = &block.terminator.kind {
            targets.insert(*target);
        }
    }
    assert!(targets.len() >= 2);
}

#[test]
fn locals_have_types_and_instructions_keep_source_spans() {
    let source = concat!(
        "fn compute(x: int) -> int:\n",
        "    var total = x + 1\n",
        "    total += 2\n",
        "    return total\n",
    );
    let module = lower_source(source);
    let function = find_function(&module, "compute");
    assert_eq!(function.locals[0].name, "x");
    assert_eq!(function.locals[0].ty, Type::int());
    assert!(function.locals[0].is_param);
    assert!(!function.locals[0].mutable);
    let total = function
        .locals
        .iter()
        .find(|local| local.name == "total")
        .expect("total local");
    assert_eq!(total.ty, Type::int());
    assert!(total.mutable);

    let mut spans = Vec::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            spans.push(instruction.span);
        }
        spans.push(block.terminator.span);
    }
    assert!(!spans.is_empty());
    for span in spans {
        assert!(span.end() <= source.len());
        assert!(span.start() <= span.end());
    }
    let return_span = function
        .blocks
        .iter()
        .find_map(|block| match &block.terminator.kind {
            TerminatorKind::Return { value: Some(_) } => Some(block.terminator.span),
            _ => None,
        })
        .expect("return with value");
    assert!(source[return_span.start()..return_span.end()].starts_with("return total"));
}

#[test]
fn tests_lower_to_separate_mir_functions_in_source_order() {
    let module = lower_source(&fixture("valid/tests.yom"));
    assert_eq!(module.tests.len(), 4);
    let names: Vec<&str> = module.tests.iter().map(|test| test.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["adds", "fails intentionally", "still runs", "loop"]
    );
    for (index, test) in module.tests.iter().enumerate() {
        assert!(test.function.symbol.is_none());
        assert!(test.function.params.is_empty());
        assert_eq!(test.function.return_type, Type::void());
        assert!(test.function.name.contains(&index.to_string()));
        assert!(!test.function.blocks.is_empty());
        assert!(test.function.blocks.len() >= 2);
    }
}

#[test]
fn assignment_operators_lower_to_copy_and_binary_then_copy() {
    let source = concat!(
        "fn main():\n",
        "    var x = 1\n",
        "    x = 2\n",
        "    x += 3\n",
        "    x -= 4\n",
    );
    let module = lower_source(source);
    let main = find_function(&module, "main");
    let ops: Vec<&InstructionKind> = main
        .blocks
        .iter()
        .flat_map(|block| block.instructions.iter())
        .map(|instruction| &instruction.kind)
        .collect();
    assert!(ops.iter().any(|kind| matches!(
        kind,
        InstructionKind::Binary {
            op: yom_mir::BinaryOp::Add,
            ..
        }
    )));
    assert!(ops.iter().any(|kind| matches!(
        kind,
        InstructionKind::Binary {
            op: yom_mir::BinaryOp::Sub,
            ..
        }
    )));
    let copies = ops
        .iter()
        .filter(|kind| matches!(kind, InstructionKind::Copy { .. }))
        .count();
    // var x initializer, x = 2, and per compound assignment a snapshot
    // copy of the old value plus the result copy (ADR-009/B2).
    assert_eq!(copies, 6);
}
