//! P3.02 borrow representation tests: lowered caller-side
//! `Borrow`/`BorrowMut`/`EndBorrow` windows around user calls and
//! structural rejection of mutated marker sequences in otherwise
//! valid lowered MIR. Mutations assert `E9000` (invalid MIR) with a
//! borrow-marker diagnostic and no verified token; they never panic.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, BlockId, ConstValue, Instruction, InstructionKind, LocalId, MirFunction, MirModule,
    Operand, Terminator, TerminatorKind, TrapKind, verify_module,
};
use yom_types::Type;

const DISPLAY_SOURCE: &str = concat!(
    "fn display(label: string, mut n: int, take tail: string):\n",
    "    print(label)\n",
    "    n += 1\n",
    "    print(tail)\n",
    "fn main():\n",
    "    let label = \"count\"\n",
    "    var n = 41\n",
    "    let tail = \"done\"\n",
    "    display(label, mut n, move tail)\n",
    "    print(n)\n",
    "    print(label)\n",
);

fn function_named<'a>(module: &'a MirModule, name: &str) -> &'a MirFunction {
    // Methods are flattened to `Struct.method` MIR names.
    let dotted = format!(".{name}");
    module
        .functions
        .iter()
        .find(|function| function.name == name || function.name.ends_with(&dotted))
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

fn local_id(function: &MirFunction, name: &str) -> LocalId {
    function
        .locals
        .iter()
        .position(|local| local.name == name)
        .map(LocalId::from_index)
        .unwrap_or_else(|| panic!("local `{name}` exists"))
}

fn lowered_verified(source: &str) -> MirModule {
    let module = lower_source(source);
    verify_module(&module).unwrap_or_else(|errors| panic!("lowered MIR verifies: {errors:?}"));
    module
}

fn marker_token(function: &MirFunction, kind: &InstructionKind) -> String {
    let (prefix, arg_index, local) = match kind {
        InstructionKind::Borrow { arg_index, local } => ("Borrow", *arg_index, *local),
        InstructionKind::BorrowMut { arg_index, local } => ("BorrowMut", *arg_index, *local),
        InstructionKind::EndBorrow { arg_index, local } => ("EndBorrow", *arg_index, *local),
        _ => unreachable!("marker_token called for a non-marker"),
    };
    let name = function
        .locals
        .get(local.index())
        .map(|entry| entry.name.as_str())
        .unwrap_or("invalid");
    format!("{prefix}({arg_index},{name})")
}

/// Window around every call to `callee` inside `caller`: the
/// contiguous start run before it in the same block, the call, and
/// the contiguous end run immediately after it.
fn call_windows(module: &MirModule, caller: &str, callee: &str) -> Vec<Vec<String>> {
    let function = function_named(module, caller);
    let symbol = function_named(module, callee)
        .symbol
        .expect("callee has a symbol");
    let mut windows = Vec::new();
    for block in &function.blocks {
        for (index, instruction) in block.instructions.iter().enumerate() {
            let InstructionKind::Call {
                target: CallTarget::Function(found),
                ..
            } = &instruction.kind
            else {
                continue;
            };
            if *found != symbol {
                continue;
            }
            let mut window = Vec::new();
            let mut start = index;
            while start > 0
                && matches!(
                    block.instructions[start - 1].kind,
                    InstructionKind::Borrow { .. } | InstructionKind::BorrowMut { .. }
                )
            {
                start -= 1;
            }
            for marker in &block.instructions[start..index] {
                window.push(marker_token(function, &marker.kind));
            }
            window.push(format!("Call({callee})"));
            let mut end = index + 1;
            while end < block.instructions.len()
                && matches!(
                    block.instructions[end].kind,
                    InstructionKind::EndBorrow { .. }
                )
            {
                window.push(marker_token(function, &block.instructions[end].kind));
                end += 1;
            }
            windows.push(window);
        }
    }
    windows
}

fn call_pos(module: &MirModule, caller: &str, callee: &str) -> (usize, usize, usize) {
    let caller_index = module
        .functions
        .iter()
        .position(|function| function.name == caller)
        .unwrap_or_else(|| panic!("function `{caller}` exists"));
    let symbol = function_named(module, callee)
        .symbol
        .expect("callee has a symbol");
    let function = &module.functions[caller_index];
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if matches!(
                &instruction.kind,
                InstructionKind::Call {
                    target: CallTarget::Function(found),
                    ..
                } if *found == symbol
            ) {
                return (caller_index, block_index, instruction_index);
            }
        }
    }
    panic!("call to `{callee}` in `{caller}` exists")
}

fn edit_call(
    module: &mut MirModule,
    caller: &str,
    callee: &str,
    edit: impl FnOnce(&mut Vec<Instruction>, usize),
) {
    let (function_index, block_index, call_index) = call_pos(module, caller, callee);
    edit(
        &mut module.functions[function_index].blocks[block_index].instructions,
        call_index,
    );
}

fn expect_borrow_invalid(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: mutated MIR must not verify"));
    assert!(!diagnostics.is_empty(), "{label}");
    for diagnostic in &diagnostics {
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::INVALID_MIR,
            "{label}: {diagnostic:?}"
        );
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.to_lowercase().contains("borrow")),
        "{label}: expected a borrow-marker diagnostic, got {diagnostics:?}"
    );
}

fn marker(template: &Instruction, mutable: bool, arg_index: usize, local: LocalId) -> Instruction {
    let kind = if mutable {
        InstructionKind::BorrowMut { arg_index, local }
    } else {
        InstructionKind::Borrow { arg_index, local }
    };
    Instruction {
        kind,
        span: template.span,
    }
}

#[test]
fn display_call_window_is_exact_and_take_is_unmarked() {
    let module = lowered_verified(DISPLAY_SOURCE);
    assert_eq!(
        call_windows(&module, "main", "display"),
        vec![vec![
            "Borrow(0,label)".to_owned(),
            "BorrowMut(1,n)".to_owned(),
            "Call(display)".to_owned(),
            "EndBorrow(1,n)".to_owned(),
            "EndBorrow(0,label)".to_owned(),
        ]]
    );
}

#[test]
fn repeated_scalar_take_and_handle_operands_follow_the_marker_rules() {
    // Repeated shared reads of one local are marked per argument.
    let repeated = concat!(
        "fn show_twice(a: string, b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    let s = \"again\"\n",
        "    show_twice(s, s)\n",
    );
    let module = lowered_verified(repeated);
    assert_eq!(
        call_windows(&module, "main", "show_twice"),
        vec![vec![
            "Borrow(0,s)".to_owned(),
            "Borrow(1,s)".to_owned(),
            "Call(show_twice)".to_owned(),
            "EndBorrow(1,s)".to_owned(),
            "EndBorrow(0,s)".to_owned(),
        ]]
    );

    // Ordinary scalar reads (here snapshotted) carry no markers.
    let scalars = concat!(
        "fn read_pair(a: int, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    read_pair(n, n + 1)\n",
    );
    let module = lowered_verified(scalars);
    assert_eq!(
        call_windows(&module, "main", "read_pair"),
        vec![vec!["Call(read_pair)".to_owned()]]
    );

    // A take-only call carries no markers.
    let take_only = concat!(
        "fn consume(take s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"x\"\n",
        "    consume(move s)\n",
    );
    let module = lowered_verified(take_only);
    assert_eq!(
        call_windows(&module, "main", "consume"),
        vec![vec!["Call(consume)".to_owned()]]
    );

    // String, buffer, array and struct reads are all marked,
    // including the Copy struct `Point`, whose payload is still a
    // handle slot.
    let handles = concat!(
        "struct Point:\n",
        "    x: int\n",
        "fn inspect(s: string, b: buffer, a: [int; 2], p: Point):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"x\"\n",
        "    let b = buffer_new()\n",
        "    let a = [1, 2]\n",
        "    let p = Point { x: 3 }\n",
        "    inspect(s, b, a, p)\n",
    );
    let module = lowered_verified(handles);
    assert_eq!(
        call_windows(&module, "main", "inspect"),
        vec![vec![
            "Borrow(0,s)".to_owned(),
            "Borrow(1,b)".to_owned(),
            "Borrow(2,a)".to_owned(),
            "Borrow(3,p)".to_owned(),
            "Call(inspect)".to_owned(),
            "EndBorrow(3,p)".to_owned(),
            "EndBorrow(2,a)".to_owned(),
            "EndBorrow(1,b)".to_owned(),
            "EndBorrow(0,s)".to_owned(),
        ]]
    );
}

#[test]
fn receivers_forwarding_nested_and_control_flow_windows() {
    // Read receiver, plain mut receiver and projected mut receiver.
    let receivers = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn read_it(self) -> int:\n",
        "        return self.n\n",
        "    fn bump(mut self):\n",
        "        self.n += 1\n",
        "struct Outer:\n",
        "    inner: Counter\n",
        "fn main():\n",
        "    var c = Counter { n: 1 }\n",
        "    print(c.read_it())\n",
        "    c.bump()\n",
        "    var o = Outer { inner: Counter { n: 5 } }\n",
        "    o.inner.bump()\n",
        "    print(c.n + o.inner.n)\n",
    );
    let module = lowered_verified(receivers);
    assert_eq!(
        call_windows(&module, "main", "read_it"),
        vec![vec![
            "Borrow(0,c)".to_owned(),
            "Call(read_it)".to_owned(),
            "EndBorrow(0,c)".to_owned(),
        ]]
    );
    let bump_windows = call_windows(&module, "main", "bump");
    assert_eq!(bump_windows.len(), 2, "{bump_windows:?}");
    assert_eq!(
        bump_windows[0],
        vec![
            "BorrowMut(0,c)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,c)".to_owned(),
        ]
    );
    assert!(
        bump_windows[1][0].starts_with("BorrowMut(0,")
            && bump_windows[1][1] == "Call(bump)"
            && bump_windows[1][2].starts_with("EndBorrow(0,"),
        "projected receiver window: {:?}",
        bump_windows[1]
    );

    // Forwarded mut arguments keep BorrowMut at each call.
    let forwarded = concat!(
        "fn bump(mut n: int):\n",
        "    n += 1\n",
        "fn outer(mut n: int):\n",
        "    bump(mut n)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    outer(mut n)\n",
    );
    let module = lowered_verified(forwarded);
    assert_eq!(
        call_windows(&module, "outer", "bump"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );
    assert_eq!(
        call_windows(&module, "main", "outer"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(outer)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );

    // Nested calls: the inner window ends before the outer window
    // begins; the outer scalar call has no markers of its own.
    let nested = concat!(
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn pair(a: int, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    pair(n, bump(mut n))\n",
    );
    let module = lowered_verified(nested);
    assert_eq!(
        call_windows(&module, "main", "bump"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );
    assert_eq!(
        call_windows(&module, "main", "pair"),
        vec![vec!["Call(pair)".to_owned()]]
    );

    // A handle returned by a nested read call is borrowed by the
    // outer call under the nested result temporary's name.
    let nested_handles = concat!(
        "fn copy_it(s: string) -> string:\n",
        "    return clone(s)\n",
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"x\"\n",
        "    show(copy_it(s))\n",
    );
    let module = lowered_verified(nested_handles);
    assert_eq!(
        call_windows(&module, "main", "copy_it"),
        vec![vec![
            "Borrow(0,s)".to_owned(),
            "Call(copy_it)".to_owned(),
            "EndBorrow(0,s)".to_owned(),
        ]]
    );
    let outer = call_windows(&module, "main", "show");
    assert_eq!(outer.len(), 1, "{outer:?}");
    assert!(
        outer[0][0].starts_with("Borrow(0,")
            && outer[0][1] == "Call(show)"
            && outer[0][2].starts_with("EndBorrow(0,"),
        "outer nested window: {:?}",
        outer[0]
    );

    // Loop and branch bodies keep their windows in their own blocks.
    let control = concat!(
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"tick\"\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        show(s)\n",
        "        i += 1\n",
        "    if i == 2:\n",
        "        show(s)\n",
    );
    let module = lowered_verified(control);
    let windows = call_windows(&module, "main", "show");
    assert_eq!(windows.len(), 2, "{windows:?}");
    for window in &windows {
        assert_eq!(
            window,
            &vec![
                "Borrow(0,s)".to_owned(),
                "Call(show)".to_owned(),
                "EndBorrow(0,s)".to_owned(),
            ]
        );
    }
}

#[test]
fn mutated_display_marker_sequences_are_rejected() {
    let base = lowered_verified(DISPLAY_SOURCE);
    let main = function_named(&base, "main");
    let label_id = local_id(main, "label");
    let n_id = local_id(main, "n");
    // A bool local to build a harmless unrelated instruction.
    let flag_id = main
        .locals
        .iter()
        .position(|local| local.ty == Type::bool())
        .map(LocalId::from_index)
        .expect("a drop-flag bool local exists");

    // Omit each start, each end, and all markers.
    for (label, start_offset, is_start) in [
        ("omit first start", 2usize, true),
        ("omit second start", 1, true),
        ("omit first end", 1, false),
        ("omit second end", 2, false),
    ] {
        let mut module = base.clone();
        edit_call(&mut module, "main", "display", |instructions, call| {
            let at = if is_start {
                call - start_offset
            } else {
                call + start_offset
            };
            instructions.remove(at);
        });
        expect_borrow_invalid(&module, label);
    }
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        for at in [call + 2, call + 1, call - 1, call - 2] {
            instructions.remove(at);
        }
    });
    expect_borrow_invalid(&module, "omit all markers");

    // Duplicate a start and an end.
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        let duplicate = instructions[call - 1].clone();
        instructions.insert(call - 1, duplicate);
    });
    expect_borrow_invalid(&module, "duplicate start");
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        let duplicate = instructions[call + 1].clone();
        instructions.insert(call + 2, duplicate);
    });
    expect_borrow_invalid(&module, "duplicate end");

    // Reorder the starts and the ends.
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        instructions.swap(call - 2, call - 1);
    });
    expect_borrow_invalid(&module, "reordered starts");
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        instructions.swap(call + 1, call + 2);
    });
    expect_borrow_invalid(&module, "reordered ends");

    // Change a start's kind in each direction.
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        let InstructionKind::Borrow { arg_index, local } = instructions[call - 2].kind else {
            panic!("first start is Borrow");
        };
        instructions[call - 2].kind = InstructionKind::BorrowMut { arg_index, local };
    });
    expect_borrow_invalid(&module, "read start changed to exclusive");
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        let InstructionKind::BorrowMut { arg_index, local } = instructions[call - 1].kind else {
            panic!("second start is BorrowMut");
        };
        instructions[call - 1].kind = InstructionKind::Borrow { arg_index, local };
    });
    expect_borrow_invalid(&module, "exclusive start changed to read");

    // Change argument indices and locals, including an invalid local.
    for (label, offset, is_start, arg_index, local) in [
        ("start index changed", 2usize, true, 1usize, label_id),
        ("start local changed", 2, true, 0, n_id),
        ("start local invalid", 2, true, 0, LocalId::from_index(999)),
        ("end index changed", 1, false, 0, n_id),
        ("end local changed", 2, false, 0, n_id),
        ("end local invalid", 2, false, 0, LocalId::from_index(999)),
    ] {
        let mut module = base.clone();
        edit_call(&mut module, "main", "display", |instructions, call| {
            let at = if is_start {
                call - offset
            } else {
                call + offset
            };
            let template = instructions[at].clone();
            instructions[at] = if is_start {
                marker(&template, false, arg_index, local)
            } else {
                Instruction {
                    kind: InstructionKind::EndBorrow { arg_index, local },
                    span: template.span,
                }
            };
        });
        expect_borrow_invalid(&module, label);
    }

    // Interleave an unrelated instruction on either side of the call.
    for (label, at_call) in [
        ("interleaved before call", true),
        ("interleaved after call", false),
    ] {
        let mut module = base.clone();
        edit_call(&mut module, "main", "display", |instructions, call| {
            let span = instructions[call].span;
            let unrelated = Instruction {
                kind: InstructionKind::Const {
                    dest: flag_id,
                    value: ConstValue::Bool(true),
                },
                span,
            };
            let at = if at_call { call } else { call + 1 };
            instructions.insert(at, unrelated);
        });
        expect_borrow_invalid(&module, label);
    }

    // Orphan a start at the end of the call block (no following call).
    let mut module = base.clone();
    edit_call(&mut module, "main", "display", |instructions, call| {
        let template = instructions[call].clone();
        instructions.push(marker(&template, false, 0, label_id));
    });
    expect_borrow_invalid(&module, "orphaned start at block end");

    // Split the window across blocks: the first start moves to a
    // fresh block that jumps to the call block.
    let mut module = base.clone();
    let (function_index, call_block, call_index) = call_pos(&module, "main", "display");
    let moved = module.functions[function_index].blocks[call_block]
        .instructions
        .remove(call_index - 2);
    let span = moved.span;
    module.functions[function_index].blocks.push(BasicBlock {
        instructions: vec![moved],
        terminator: Terminator {
            kind: TerminatorKind::Goto {
                target: BlockId::from_index(call_block),
            },
            span,
        },
        span,
    });
    expect_borrow_invalid(&module, "start split into another block");
}

#[test]
fn markers_attached_to_builtin_scalar_and_take_calls_are_rejected() {
    // Builtin call carrying a marker.
    let mut module = lowered_verified(DISPLAY_SOURCE);
    let main_index = module
        .functions
        .iter()
        .position(|function| function.name == "main")
        .expect("main");
    let label_id = local_id(&module.functions[main_index], "label");
    let mut placed = false;
    for block in &mut module.functions[main_index].blocks {
        for index in 0..block.instructions.len() {
            if matches!(
                block.instructions[index].kind,
                InstructionKind::Call {
                    target: CallTarget::Print,
                    ..
                }
            ) {
                let template = block.instructions[index].clone();
                block
                    .instructions
                    .insert(index, marker(&template, false, 0, label_id));
                placed = true;
                break;
            }
        }
        if placed {
            break;
        }
    }
    assert!(placed, "a print call exists in main");
    expect_borrow_invalid(&module, "marker attached to print");

    // Scalar read call carrying a marker.
    let scalar_source = concat!(
        "fn read_it(a: int):\n",
        "    print(a)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    read_it(n)\n",
    );
    let mut module = lowered_verified(scalar_source);
    edit_call(&mut module, "main", "read_it", |instructions, call| {
        let local = match &instructions[call].kind {
            InstructionKind::Call { args, .. } => match args.first() {
                Some(Operand::Local(local)) => *local,
                other => panic!("scalar call operand is a local: {other:?}"),
            },
            other => panic!("scalar call is a call: {other:?}"),
        };
        let template = instructions[call].clone();
        instructions.insert(call, marker(&template, false, 0, local));
    });
    expect_borrow_invalid(&module, "marker attached to scalar read");

    // Take-only call carrying a marker.
    let take_source = concat!(
        "fn consume(take s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"x\"\n",
        "    consume(move s)\n",
    );
    let mut module = lowered_verified(take_source);
    edit_call(&mut module, "main", "consume", |instructions, call| {
        let local = match &instructions[call].kind {
            InstructionKind::Call { args, .. } => match args.first() {
                Some(Operand::Local(local)) => *local,
                other => panic!("take call operand is a local: {other:?}"),
            },
            other => panic!("take call is a call: {other:?}"),
        };
        let template = instructions[call].clone();
        instructions.insert(call, marker(&template, false, 0, local));
    });
    expect_borrow_invalid(&module, "marker attached to take call");
}

#[test]
fn unreachable_blocks_are_checked_structurally() {
    let base = lowered_verified(DISPLAY_SOURCE);
    let (function_index, _block_index, call_index) = call_pos(&base, "main", "display");
    let main = &base.functions[function_index];
    let call_instruction = &main.blocks[_block_index].instructions[call_index];
    let span = call_instruction.span;
    let label_id = local_id(main, "label");
    let n_id = local_id(main, "n");
    let template = call_instruction.clone();
    let correct_window = vec![
        marker(&template, false, 0, label_id),
        marker(&template, true, 1, n_id),
        call_instruction.clone(),
        Instruction {
            kind: InstructionKind::EndBorrow {
                arg_index: 1,
                local: n_id,
            },
            span,
        },
        Instruction {
            kind: InstructionKind::EndBorrow {
                arg_index: 0,
                local: label_id,
            },
            span,
        },
    ];

    // Correct markers in an unreachable block still verify.
    let mut module = base.clone();
    module.functions[function_index].blocks.push(BasicBlock {
        instructions: correct_window.clone(),
        terminator: Terminator {
            kind: TerminatorKind::Trap {
                kind: TrapKind::Unreachable,
            },
            span,
        },
        span,
    });
    verify_module(&module)
        .unwrap_or_else(|errors| panic!("correct unreachable window verifies: {errors:?}"));

    // The same call without markers in an unreachable block fails.
    let mut module = base.clone();
    module.functions[function_index].blocks.push(BasicBlock {
        instructions: vec![call_instruction.clone()],
        terminator: Terminator {
            kind: TerminatorKind::Trap {
                kind: TrapKind::Unreachable,
            },
            span,
        },
        span,
    });
    expect_borrow_invalid(&module, "unreachable call without markers");

    // An orphan marker alone in an unreachable block fails.
    let mut module = base;
    module.functions[function_index].blocks.push(BasicBlock {
        instructions: vec![marker(&template, false, 0, label_id)],
        terminator: Terminator {
            kind: TerminatorKind::Trap {
                kind: TrapKind::Unreachable,
            },
            span,
        },
        span,
    });
    expect_borrow_invalid(&module, "orphaned marker in unreachable block");
}
