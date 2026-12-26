//! Phase 2 MIR verifier and interpreter tests for owned heap values,
//! ownership instructions and leak detection.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, CallTarget, ConstValue, ExecutionOutcome, Instruction, InstructionKind,
    Interpreter, LocalId, MirField, MirFunction, MirLocal, MirModule, MirStruct, Operand,
    Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, MAX_ARRAY_LENGTH, Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(diagnostics.iter().all(|diagnostic| {
        diagnostic.code == DiagnosticCode::INVALID_MIR && diagnostic.message.contains("invalid MIR")
    }));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

fn phase2_source() -> &'static str {
    concat!(
        "struct S:\n",
        "    x: int\n",
        "fn main():\n",
        "    var s = S { x: 1 }\n",
        "    var xs: [int; 2] = [1, 2]\n",
        "    let c = clone(s)\n",
        "    print(s.x + xs[0] + c.x)\n",
    )
}

#[test]
fn lowers_phase2_instructions_and_verifies() {
    let module = lower_source(phase2_source());
    assert!(!module.structs.is_empty());
    let kinds: Vec<String> = module
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instructions.iter())
        .map(|instruction| format!("{:?}", instruction.kind))
        .collect();
    assert!(kinds.iter().any(|kind| kind.starts_with("StructAlloc")));
    assert!(kinds.iter().any(|kind| kind.starts_with("FieldStore")));
    assert!(kinds.iter().any(|kind| kind.starts_with("ArrayAlloc")));
    assert!(kinds.iter().any(|kind| kind.starts_with("IndexStore")));
    assert!(kinds.iter().any(|kind| kind.starts_with("IndexLoad")));
    assert!(kinds.iter().any(|kind| kind.starts_with("Clone")));
    verify_module(&module).expect("phase2 module verifies");
}

#[test]
fn verifier_rejects_unknown_struct_symbol_and_index_length_mismatch() {
    let module = lower_source(phase2_source());
    let mut unknown = module.clone();
    let function = &mut unknown.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::StructAlloc { struct_symbol, .. } = &mut instruction.kind {
                *struct_symbol = SymbolId::from_index(999);
                changed = true;
            }
        }
    }
    assert!(changed);
    expect_invalid(&unknown, "unknown symbol");

    let mut bad_length = module.clone();
    let function = &mut bad_length.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { length, .. } = &mut instruction.kind {
                *length += 1;
                changed = true;
                break;
            }
        }
        if changed {
            break;
        }
    }
    assert!(changed);
    expect_invalid(&bad_length, "index load length does not match array type");

    let mut bad_field_value = module;
    let function = &mut bad_field_value.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::FieldStore { value, .. } = &mut instruction.kind {
                *value = Operand::Const(ConstValue::Bool(true));
                changed = true;
                break;
            }
        }
        if changed {
            break;
        }
    }
    assert!(changed);
    expect_invalid(&bad_field_value, "constant does not match expected type");
}

#[test]
fn interpreter_reports_live_allocation_leak_on_normal_exit() {
    let span = sp();
    let function = MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals: vec![MirLocal {
            ty: Type::primitive(Primitive::String),
            name: "leaked".to_owned(),
            span: Some(span),
            mutable: false,
            is_param: false,
            is_borrowed: false,
        }],
        blocks: vec![BasicBlock {
            instructions: vec![Instruction {
                kind: InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "forever".to_owned(),
                },
                span,
            }],
            terminator: Terminator {
                kind: TerminatorKind::Return { value: None },
                span,
            },
            span,
        }],
        return_type: Type::void(),
        span,
    };
    let module = MirModule {
        structs: Vec::new(),
        functions: vec![function],
        tests: Vec::new(),
    };
    let verified = verify_module(&module).expect("structurally valid MIR");
    let result = Interpreter::new().run_main(&verified);
    match result.outcome {
        ExecutionOutcome::InternalError(message) => {
            assert!(message.contains("memory leak"), "{message}");
            assert!(message.contains('1'), "{message}");
        }
        other => panic!("expected leak internal error, got {other:?}"),
    }
}

fn local(ty: Type, name: &str) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: false,
        is_param: false,
        is_borrowed: false,
    }
}

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn block(instructions: Vec<Instruction>, kind: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator { kind, span: sp() },
        span: sp(),
    }
}

fn void_main(locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals,
        blocks,
        return_type: Type::void(),
        span: sp(),
    }
}

#[test]
fn early_exit_drop_order_is_reverse_across_nested_scopes() {
    let module = lower_source(concat!(
        "fn early(flag: bool) -> int:\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    if flag:\n",
        "        let c = \"c\"\n",
        "        let d = \"d\"\n",
        "        return 1\n",
        "    return 0\n",
        "fn loop_order():\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        let a = \"a\"\n",
        "        let b = \"b\"\n",
        "        if i == 0:\n",
        "            let c = \"c\"\n",
        "            continue\n",
        "        let d = \"d\"\n",
        "        break\n",
        "fn normal():\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    print(a)\n",
    ));
    fn named_drops(module: &MirModule, function_name: &str) -> Vec<String> {
        let function = module
            .functions
            .iter()
            .find(|function| function.name == function_name)
            .expect("function");
        function
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::Drop { local } => {
                    let name = &function.locals[local.index()].name;
                    if name.len() == 1 && matches!(name.as_str(), "a" | "b" | "c" | "d") {
                        Some(name.clone())
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .collect()
    }
    assert_eq!(
        named_drops(&module, "early"),
        vec!["d", "c", "b", "a", "b", "a"]
    );
    assert_eq!(
        named_drops(&module, "loop_order"),
        vec!["c", "b", "a", "d", "b", "a"]
    );
    assert_eq!(named_drops(&module, "normal"), vec!["b", "a"]);
}

#[test]
fn verifier_rejects_uninitialized_clone_drop_call_and_bad_metadata() {
    let string_ty = Type::primitive(Primitive::String);
    let clone_uninit = MirModule {
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(string_ty, "x"), local(string_ty, "y")],
            vec![block(
                vec![instruction(InstructionKind::Clone {
                    dest: LocalId::from_index(1),
                    source: Operand::Local(LocalId::from_index(0)),
                })],
                TerminatorKind::Return { value: None },
            )],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&clone_uninit, "uninitialized local %0 in clone");

    let drop_uninit = MirModule {
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(string_ty, "x")],
            vec![block(
                vec![instruction(InstructionKind::Drop {
                    local: LocalId::from_index(0),
                })],
                TerminatorKind::Return { value: None },
            )],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&drop_uninit, "uninitialized local %0 in drop");

    let call_clone_uninit = MirModule {
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(string_ty, "x"), local(string_ty, "y")],
            vec![block(
                vec![instruction(InstructionKind::Call {
                    dest: Some(LocalId::from_index(1)),
                    target: CallTarget::Clone,
                    args: vec![Operand::Local(LocalId::from_index(0))],
                })],
                TerminatorKind::Return { value: None },
            )],
        )],
        tests: Vec::new(),
    };
    expect_invalid(
        &call_clone_uninit,
        "uninitialized local %0 in clone argument",
    );

    // A conditional drop guarded by its compiler-generated flag is valid even
    // when the local is not definitely initialized on the fallthrough path.
    let guarded_drop = MirModule {
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(string_ty, "x"), local(Type::bool(), "$flag_0")],
            vec![
                block(
                    vec![instruction(InstructionKind::Const {
                        dest: LocalId::from_index(1),
                        value: ConstValue::Bool(false),
                    })],
                    TerminatorKind::Branch {
                        condition: Operand::Local(LocalId::from_index(1)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![instruction(InstructionKind::Drop {
                        local: LocalId::from_index(0),
                    })],
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
        )],
        tests: Vec::new(),
    };
    verify_module(&guarded_drop).expect("flag-guarded drop verifies");

    let bad_struct = MirModule {
        structs: vec![MirStruct {
            symbol: SymbolId::from_index(0),
            name: "S".to_owned(),
            fields: vec![MirField {
                name: "x".to_owned(),
                ty: Type::int(),
                offset: 100,
            }],
            copyable: true,
            layout: Layout { size: 8, align: 8 },
        }],
        functions: Vec::new(),
        tests: Vec::new(),
    };
    expect_invalid(&bad_struct, "exceeds layout size");

    let duplicate_struct = MirModule {
        structs: vec![
            MirStruct {
                symbol: SymbolId::from_index(0),
                name: "A".to_owned(),
                fields: Vec::new(),
                copyable: true,
                layout: Layout { size: 0, align: 1 },
            },
            MirStruct {
                symbol: SymbolId::from_index(0),
                name: "B".to_owned(),
                fields: Vec::new(),
                copyable: true,
                layout: Layout { size: 0, align: 1 },
            },
        ],
        functions: Vec::new(),
        tests: Vec::new(),
    };
    expect_invalid(&duplicate_struct, "duplicate struct symbol");

    let oversized_array = Type::Array {
        element: ArrayElement::Primitive(Primitive::Int),
        length: MAX_ARRAY_LENGTH + 1,
    };
    let bad_local = MirModule {
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(oversized_array, "xs")],
            vec![block(Vec::new(), TerminatorKind::Return { value: None })],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&bad_local, "has invalid type");
}
