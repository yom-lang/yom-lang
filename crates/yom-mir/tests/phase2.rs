//! Phase 2 MIR verifier and interpreter tests for owned heap values,
//! ownership instructions and leak detection.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, CallTarget, ConstValue, ExecutionOutcome, Instruction, InstructionKind,
    Interpreter, LocalId, MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule,
    MirStruct, MirVariant, Operand, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, MAX_AGGREGATE_BYTES, MAX_ARRAY_LENGTH, Primitive, Type};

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
            param_mode: yom_mir::ParamMode::Read,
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
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let module = MirModule {
        enums: Vec::new(),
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
        param_mode: yom_mir::ParamMode::Read,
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
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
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
        enums: Vec::new(),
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
        enums: Vec::new(),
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
        enums: Vec::new(),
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
        enums: Vec::new(),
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
        enums: Vec::new(),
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
            destruction_hook: None,
            collection: None,
        }],
        functions: Vec::new(),
        tests: Vec::new(),
    };
    expect_invalid(&bad_struct, "exceeds layout size");

    let duplicate_struct = MirModule {
        enums: Vec::new(),
        structs: vec![
            MirStruct {
                symbol: SymbolId::from_index(0),
                name: "A".to_owned(),
                fields: Vec::new(),
                copyable: true,
                layout: Layout { size: 0, align: 1 },
                destruction_hook: None,
                collection: None,
            },
            MirStruct {
                symbol: SymbolId::from_index(0),
                name: "B".to_owned(),
                fields: Vec::new(),
                copyable: true,
                layout: Layout { size: 0, align: 1 },
                destruction_hook: None,
                collection: None,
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
        enums: Vec::new(),
        structs: Vec::new(),
        functions: vec![void_main(
            vec![local(oversized_array, "xs")],
            vec![block(Vec::new(), TerminatorKind::Return { value: None })],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&bad_local, "has invalid type");
}

fn metadata_module(structs: Vec<MirStruct>) -> MirModule {
    MirModule {
        enums: Vec::new(),
        structs,
        functions: Vec::new(),
        tests: Vec::new(),
    }
}

fn struct_field(name: &str, ty: Type, offset: usize) -> MirField {
    MirField {
        name: name.to_owned(),
        ty,
        offset,
    }
}

/// Builds an acyclic chain `S0 -> S1 -> ... -> S{count-1} -> int`.
///
/// Each struct has a single `next` field at offset 0 with an 8/8 layout and
/// `copyable: true`; the final struct's field is the `int` leaf. Callers can
/// mutate the returned module to derive cyclic variants of the same chain.
fn nominal_chain_module(count: usize) -> MirModule {
    assert!(count > 0, "chain needs at least the leaf struct");
    metadata_module(
        (0..count)
            .map(|index| {
                let next = if index + 1 < count {
                    Type::Struct(SymbolId::from_index(index + 1))
                } else {
                    Type::int()
                };
                MirStruct {
                    symbol: SymbolId::from_index(index),
                    name: format!("S{index}"),
                    fields: vec![struct_field("next", next, 0)],
                    copyable: true,
                    layout: Layout { size: 8, align: 8 },
                    destruction_hook: None,
                    collection: None,
                }
            })
            .collect(),
    )
}

#[test]
fn lowering_uses_physical_handle_slot_offsets_for_struct_metadata() {
    let module = lower_source(concat!(
        "struct Tiny:\n",
        "    x: u8\n",
        "struct Mixed:\n",
        "    a: u8\n",
        "    child: Tiny\n",
        "    tail: u8\n",
        "struct EmptyField:\n",
        "    xs: [u8; 0]\n",
        "struct Wide:\n",
        "    a: int\n",
        "    b: int\n",
        "fn main():\n",
        "    let t = Tiny { x: 1 }\n",
        "    let m = Mixed { a: 2, child: t, tail: 3 }\n",
        "    let e = EmptyField { xs: [] }\n",
        "    let e2 = clone(e)\n",
        "    let w = Wide { a: 4, b: 5 }\n",
        "    let ws: [Wide; 2] = [w, w]\n",
        "    print(m.tail)\n",
        "    print(ws[1].b)\n",
    ));
    let tiny = module
        .structs
        .iter()
        .find(|structure| structure.name == "Tiny")
        .expect("Tiny metadata");
    assert_eq!(tiny.layout, Layout { size: 1, align: 1 });
    assert_eq!(tiny.fields[0].offset, 0);

    let mixed = module
        .structs
        .iter()
        .find(|structure| structure.name == "Mixed")
        .expect("Mixed metadata");
    assert_eq!(
        mixed
            .fields
            .iter()
            .map(|field| field.offset)
            .collect::<Vec<_>>(),
        vec![0, 8, 16]
    );
    assert_eq!(mixed.layout, Layout { size: 24, align: 8 });

    let empty = module
        .structs
        .iter()
        .find(|structure| structure.name == "EmptyField")
        .expect("EmptyField metadata");
    assert_eq!(empty.fields[0].offset, 0);
    assert_eq!(empty.layout, Layout { size: 8, align: 8 });

    verify_module(&module).expect("physical metadata verifies");
}

#[test]
fn verifier_rejects_invalid_physical_struct_metadata() {
    let u8_ty = Type::primitive(Primitive::U8);

    let overlap = metadata_module(vec![MirStruct {
        symbol: SymbolId::from_index(0),
        name: "Overlap".to_owned(),
        fields: vec![
            struct_field("a", u8_ty, 0),
            struct_field("b", Type::int(), 0),
        ],
        copyable: true,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }]);
    expect_invalid(&overlap, "overlap");

    let undersized = metadata_module(vec![MirStruct {
        symbol: SymbolId::from_index(0),
        name: "Undersized".to_owned(),
        fields: vec![
            struct_field("a", Type::int(), 0),
            struct_field("b", u8_ty, 8),
        ],
        copyable: true,
        layout: Layout { size: 9, align: 8 },
        destruction_hook: None,
        collection: None,
    }]);
    expect_invalid(&undersized, "undersized");

    let unknown = metadata_module(vec![MirStruct {
        symbol: SymbolId::from_index(0),
        name: "UnknownField".to_owned(),
        fields: vec![struct_field("x", Type::Struct(SymbolId::from_index(99)), 0)],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    }]);
    expect_invalid(&unknown, "unknown struct");

    let cycle = metadata_module(vec![
        MirStruct {
            symbol: SymbolId::from_index(0),
            name: "A".to_owned(),
            fields: vec![struct_field("b", Type::Struct(SymbolId::from_index(1)), 0)],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        },
        MirStruct {
            symbol: SymbolId::from_index(1),
            name: "B".to_owned(),
            fields: vec![struct_field("a", Type::Struct(SymbolId::from_index(0)), 0)],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        },
    ]);
    expect_invalid(&cycle, "cycle");

    let oversized = metadata_module(vec![MirStruct {
        symbol: SymbolId::from_index(0),
        name: "Oversized".to_owned(),
        fields: vec![struct_field("x", u8_ty, 0)],
        copyable: true,
        layout: Layout {
            size: MAX_AGGREGATE_BYTES + 1,
            align: 1,
        },
        destruction_hook: None,
        collection: None,
    }]);
    expect_invalid(&oversized, "exceeds the Phase 2 limit");

    let misaligned = metadata_module(vec![MirStruct {
        symbol: SymbolId::from_index(0),
        name: "Misaligned".to_owned(),
        fields: vec![struct_field("value", Type::primitive(Primitive::U64), 1)],
        copyable: true,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }]);
    expect_invalid(&misaligned, "is not aligned");
}

#[test]
fn nominal_graph_deep_chain() {
    let module = nominal_chain_module(8192);
    verify_module(&module).expect("8192-deep nominal chain verifies");
}

#[test]
fn nominal_graph_deep_cycle() {
    let mut module = nominal_chain_module(8192);
    let last = module.structs.len() - 1;
    module.structs[last].fields[0].ty = Type::Struct(SymbolId::from_index(0));
    for structure in &mut module.structs {
        structure.copyable = false;
    }
    let diagnostics = verify_module(&module).expect_err("cyclic chain yields no VerifiedMir");
    assert_eq!(diagnostics.len(), 1, "diagnostics: {diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
    assert!(diagnostic.span.is_none(), "diagnostic: {diagnostic:?}");
    assert!(
        diagnostic
            .message
            .contains("struct `S8191` has a recursive by-value field cycle involving `S0`"),
        "diagnostic: {diagnostic:?}"
    );
}

/// Builds 32 levels of paired references to one shared next struct:
/// `S0`..`S30` each hold two fields at offsets 0 and 8 naming the same
/// next struct, and the terminal level holds an `int` pair. A naive
/// per-path walk re-expands the shared successor at every level.
fn nominal_shared_module() -> MirModule {
    metadata_module(
        (0..32)
            .map(|level| {
                let (left, right) = if level + 1 < 32 {
                    let next = Type::Struct(SymbolId::from_index(level + 1));
                    (next, next)
                } else {
                    (Type::int(), Type::int())
                };
                MirStruct {
                    symbol: SymbolId::from_index(level),
                    name: format!("S{level}"),
                    fields: vec![
                        struct_field("left", left, 0),
                        struct_field("right", right, 8),
                    ],
                    copyable: true,
                    layout: Layout { size: 16, align: 8 },
                    destruction_hook: None,
                    collection: None,
                }
            })
            .collect(),
    )
}

#[test]
fn nominal_graph_shared() {
    let module = nominal_shared_module();
    verify_module(&module).expect("shared nominal graph verifies");
    let mut forged = module;
    forged.structs[0].copyable = false;
    expect_invalid(
        &forged,
        "struct `S0` copyable false does not match computed copyability true",
    );
}

/// Builds `Root -> Wrap(enum array payload) -> [Leaf; 2] -> leaf` with
/// consistent stored copyable bits for the given leaf type.
fn nominal_mixed_module(leaf_ty: Type, leaf_copyable: bool) -> MirModule {
    let root = SymbolId::from_index(0);
    let leaf = SymbolId::from_index(1);
    let wrap = SymbolId::from_index(2);
    MirModule {
        structs: vec![
            MirStruct {
                symbol: root,
                name: "Root".to_owned(),
                fields: vec![struct_field("payload", Type::Enum(wrap), 0)],
                copyable: leaf_copyable,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
            },
            MirStruct {
                symbol: leaf,
                name: "Leaf".to_owned(),
                fields: vec![struct_field("value", leaf_ty, 0)],
                copyable: leaf_copyable,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
            },
        ],
        enums: vec![MirEnum {
            symbol: wrap,
            name: "Wrap".to_owned(),
            variants: vec![MirVariant {
                name: "Wrap".to_owned(),
                discriminant: 0,
                payload: vec![MirEnumField {
                    ty: Type::Array {
                        element: ArrayElement::Struct(leaf),
                        length: 2,
                    },
                    offset: 8,
                }],
            }],
            copyable: leaf_copyable,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }],
        functions: Vec::new(),
        tests: Vec::new(),
    }
}

#[test]
fn nominal_graph_mixed() {
    let copy_module = nominal_mixed_module(Type::int(), true);
    verify_module(&copy_module).expect("Copy mixed nominal chain verifies");
    let string_module = nominal_mixed_module(Type::primitive(Primitive::String), false);
    verify_module(&string_module).expect("non-Copy string-leaf mixed chain verifies");
    // Forge only the root bit of the consistent non-Copy module; the
    // verifier recomputes copyability and reports the exact reason.
    let mut forged = string_module;
    forged.structs[0].copyable = true;
    expect_invalid(
        &forged,
        "struct `Root` copyable true does not match computed copyability false",
    );
}
