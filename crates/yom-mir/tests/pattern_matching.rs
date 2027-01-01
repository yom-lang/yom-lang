//! P3.07 MIR verifier tests: hand-built `EnumDispatch`/`EnumUnpack`
//! modules. Valid dispatch+unpack verifies (and runs leak-free in
//! the interpreter); malformed dispatch edges, wrong-path or
//! repeated/aliased unpacks, incomplete construction, borrowed or
//! derived shells, and stale refinements are rejected with `E9000`
//! and never executed (ADR-013).

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, ConstValue, EnumEdge, ExecutionOutcome, Instruction, InstructionKind,
    Interpreter, LocalId, MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule,
    MirStruct, MirVariant, Operand, ParamMode, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Layout, Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}
fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}
fn bid(index: usize) -> BlockId {
    BlockId::from_index(index)
}
fn sym(index: usize) -> SymbolId {
    SymbolId::from_index(index)
}
fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}
fn local(ty: Type) -> MirLocal {
    MirLocal {
        ty,
        name: "local".to_owned(),
        span: Some(sp()),
        mutable: true,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}
fn param_local(ty: Type, mode: ParamMode) -> MirLocal {
    MirLocal {
        ty,
        name: "param".to_owned(),
        span: Some(sp()),
        mutable: mode.is_exclusive(),
        is_param: true,
        is_borrowed: false,
        param_mode: mode,
    }
}
fn block(instructions: Vec<Instruction>, terminator: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator {
            kind: terminator,
            span: sp(),
        },
        span: sp(),
    }
}
fn goto(target: usize) -> TerminatorKind {
    TerminatorKind::Goto {
        target: bid(target),
    }
}
fn dispatch(object: LocalId, enum_symbol: SymbolId, edges: &[(usize, usize)]) -> TerminatorKind {
    TerminatorKind::EnumDispatch {
        object: Operand::Local(object),
        enum_symbol,
        edges: edges
            .iter()
            .map(|(variant_index, target)| EnumEdge {
                variant_index: *variant_index,
                target: bid(*target),
            })
            .collect(),
    }
}
fn unpack(
    object: LocalId,
    enum_symbol: SymbolId,
    variant_index: usize,
    dests: &[usize],
) -> Instruction {
    instruction(InstructionKind::EnumUnpack {
        object,
        enum_symbol,
        variant_index,
        dests: dests.iter().map(|d| lid(*d)).collect(),
    })
}
fn function(
    name: &str,
    symbol: usize,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
    return_type: Type,
) -> MirFunction {
    MirFunction {
        symbol: Some(sym(symbol)),
        name: name.to_owned(),
        params,
        locals,
        blocks,
        return_type,
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}
fn main_fn(locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirFunction {
    function("main", 50, Vec::new(), locals, blocks, Type::void())
}
fn module(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        structs: vec![holder_struct()],
        enums: vec![color_enum(), shape_enum(), label_enum()],
        functions,
        tests: Vec::new(),
    }
}
fn field(ty: Type, offset: usize) -> MirEnumField {
    MirEnumField { ty, offset }
}
fn color_enum() -> MirEnum {
    MirEnum {
        symbol: sym(0),
        name: "Color".to_owned(),
        variants: vec![
            MirVariant {
                name: "Red".to_owned(),
                discriminant: 0,
                payload: vec![],
            },
            MirVariant {
                name: "Green".to_owned(),
                discriminant: 1,
                payload: vec![],
            },
            MirVariant {
                name: "Blue".to_owned(),
                discriminant: 2,
                payload: vec![],
            },
        ],
        copyable: true,
        payload_offset: 4,
        layout: Layout { size: 4, align: 4 },
    }
}
fn shape_enum() -> MirEnum {
    MirEnum {
        symbol: sym(1),
        name: "Shape".to_owned(),
        variants: vec![
            MirVariant {
                name: "Circle".to_owned(),
                discriminant: 0,
                payload: vec![field(Type::primitive(Primitive::Float), 8)],
            },
            MirVariant {
                name: "Rect".to_owned(),
                discriminant: 1,
                payload: vec![
                    field(Type::primitive(Primitive::Float), 8),
                    field(Type::primitive(Primitive::Float), 16),
                ],
            },
            MirVariant {
                name: "Empty".to_owned(),
                discriminant: 2,
                payload: vec![],
            },
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 24, align: 8 },
    }
}
fn label_enum() -> MirEnum {
    MirEnum {
        symbol: sym(2),
        name: "Label".to_owned(),
        variants: vec![
            MirVariant {
                name: "Text".to_owned(),
                discriminant: 5,
                payload: vec![field(Type::primitive(Primitive::String), 8)],
            },
            MirVariant {
                name: "Blank".to_owned(),
                discriminant: 3,
                payload: vec![],
            },
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}
fn holder_struct() -> MirStruct {
    MirStruct {
        symbol: sym(3),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "label".to_owned(),
            ty: Type::Enum(sym(2)),
            offset: 0,
        }],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}
fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(!diagnostics.is_empty());
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected `{needle}` in {diagnostics:?}"
    );
}
fn expect_valid(module: &MirModule) {
    assert!(
        verify_module(module).is_ok(),
        "{:?}",
        verify_module(module).err()
    );
}

/// Standard label locals: 0 = shell, 1 = string dest, 2 = string
/// temp, 3 = int scratch.
fn label_locals() -> Vec<MirLocal> {
    vec![
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
        local(Type::primitive(Primitive::String)),
        local(Type::int()),
    ]
}
fn alloc_text() -> Vec<Instruction> {
    vec![
        instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(2),
            variant_index: 0,
        }),
        instruction(InstructionKind::MakeString {
            dest: lid(2),
            value: "hi".to_owned(),
        }),
        instruction(InstructionKind::EnumFieldStore {
            object: lid(0),
            enum_symbol: sym(2),
            variant_index: 0,
            field_index: 0,
            value: Operand::Local(lid(2)),
        }),
    ]
}

#[test]
fn valid_dispatch_and_atomic_unpack_verify_and_run() {
    let blocks = vec![
        block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
        block(
            vec![
                unpack(lid(0), sym(2), 0, &[1]),
                instruction(InstructionKind::Drop { local: lid(1) }),
            ],
            goto(3),
        ),
        block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
        block(vec![], TerminatorKind::Return { value: None }),
    ];
    let module = module(vec![main_fn(label_locals(), blocks)]);
    expect_valid(&module);
    let verified = verify_module(&module).expect("verified");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "");
}

#[test]
fn valid_take_parameter_dispatch_unpack_verifies() {
    let locals = vec![
        param_local(Type::Enum(sym(2)), ParamMode::Take),
        local(Type::primitive(Primitive::String)),
    ];
    let blocks = vec![
        block(vec![], dispatch(lid(0), sym(2), &[(1, 2), (0, 1)])),
        block(
            vec![
                unpack(lid(0), sym(2), 0, &[1]),
                instruction(InstructionKind::Drop { local: lid(1) }),
            ],
            goto(3),
        ),
        block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
        block(vec![], TerminatorKind::Return { value: None }),
    ];
    let function = function("show", 50, vec![lid(0)], locals, blocks, Type::void());
    expect_valid(&module(vec![function]));
}

#[test]
fn unpack_on_statically_known_complete_variant_verifies() {
    // A locally constructed value never needs a dispatch to learn
    // its variant; complete known-variant unpacking is sound.
    let mut instructions = alloc_text();
    instructions.push(unpack(lid(0), sym(2), 0, &[1]));
    instructions.push(instruction(InstructionKind::Drop { local: lid(1) }));
    let blocks = vec![block(instructions, TerminatorKind::Return { value: None })];
    expect_valid(&module(vec![main_fn(label_locals(), blocks)]));
}

#[test]
fn malformed_dispatch_edges_are_rejected() {
    // Missing variant edge.
    let missing = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1)])),
            block(vec![], goto(2)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![missing]), "exactly one edge per variant");

    // Duplicate variant edge.
    let duplicate = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (0, 2)])),
            block(vec![], goto(3)),
            block(vec![], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![duplicate]), "duplicate edge");

    // Unknown variant index.
    let unknown = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (7, 2)])),
            block(vec![], goto(3)),
            block(vec![], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![unknown]), "unknown variant index");

    // Undefined target block.
    let bad_target = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 9)])),
            block(vec![], goto(2)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![bad_target]), "not a defined block");

    // Wrong enum symbol for the object's type.
    let wrong_enum = main_fn(
        label_locals(),
        vec![
            block(
                alloc_text(),
                dispatch(lid(0), sym(0), &[(0, 1), (1, 2), (2, 2)]),
            ),
            block(vec![], goto(2)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![wrong_enum]), "enum dispatch object");

    // Dispatch on an uninitialized local.
    let uninitialized = main_fn(
        label_locals(),
        vec![
            block(vec![], dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![], goto(3)),
            block(vec![], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![uninitialized]), "uninitialized local");

    // A constant dispatch object is not a local shell.
    let const_object = main_fn(
        label_locals(),
        vec![block(
            vec![],
            TerminatorKind::EnumDispatch {
                object: Operand::Const(ConstValue::Int(0)),
                enum_symbol: sym(2),
                edges: vec![
                    EnumEdge {
                        variant_index: 0,
                        target: bid(0),
                    },
                    EnumEdge {
                        variant_index: 1,
                        target: bid(0),
                    },
                ],
            },
        )],
    );
    // The scrutinee block above also lacks reachable exits; the
    // dispatch-object diagnostic is the one named here.
    let diagnostics = verify_module(&module(vec![const_object]))
        .expect_err("const dispatch object should be rejected");
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("enum dispatch object must be a local")),
        "{diagnostics:?}"
    );
}

#[test]
fn wrong_path_and_stale_refinement_unpacks_are_rejected() {
    // Unpacking Text on the Blank edge: the refinement for that edge
    // names Blank, not Text.
    let wrong_path = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![unpack(lid(0), sym(2), 0, &[1])], goto(3)),
            block(vec![unpack(lid(0), sym(2), 0, &[1])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![wrong_path]), "does not match active variant");

    // Stale refinement: after the Text edge refines the shell,
    // replacing the slot with a Blank value clears the refinement;
    // unpacking Text must use the new known variant and fail.
    let locals = vec![
        local(Type::Enum(sym(2))),
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
        local(Type::primitive(Primitive::String)),
    ];
    let mut entry = alloc_text();
    entry.push(instruction(InstructionKind::EnumAlloc {
        dest: lid(1),
        enum_symbol: sym(2),
        variant_index: 1,
    }));
    let stale = main_fn(
        locals,
        vec![
            block(entry, dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(
                vec![
                    instruction(InstructionKind::Move {
                        dest: lid(0),
                        source: lid(1),
                    }),
                    unpack(lid(0), sym(2), 0, &[3]),
                ],
                goto(3),
            ),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![stale]), "does not match active variant 1");
}

#[test]
fn unpack_ownership_violations_are_rejected() {
    // Repeated extraction: the shell is consumed by the first unpack.
    let repeated = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(
                vec![
                    unpack(lid(0), sym(2), 0, &[1]),
                    unpack(lid(0), sym(2), 0, &[1]),
                ],
                goto(3),
            ),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![repeated]), "moved-from local");

    // Aliased destinations.
    let shape_locals = vec![
        local(Type::Enum(sym(1))),
        local(Type::primitive(Primitive::Float)),
        local(Type::primitive(Primitive::Float)),
    ];
    let rect_entry = vec![
        instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(1),
            variant_index: 1,
        }),
        instruction(InstructionKind::EnumFieldStore {
            object: lid(0),
            enum_symbol: sym(1),
            variant_index: 1,
            field_index: 0,
            value: Operand::Const(ConstValue::Float64(1.0)),
        }),
        instruction(InstructionKind::EnumFieldStore {
            object: lid(0),
            enum_symbol: sym(1),
            variant_index: 1,
            field_index: 1,
            value: Operand::Const(ConstValue::Float64(2.0)),
        }),
    ];
    let aliased = main_fn(
        shape_locals.clone(),
        vec![
            block(
                rect_entry.clone(),
                dispatch(lid(0), sym(1), &[(0, 1), (1, 2), (2, 3)]),
            ),
            block(vec![unpack(lid(0), sym(1), 0, &[1])], goto(4)),
            block(vec![unpack(lid(0), sym(1), 1, &[1, 1])], goto(4)),
            block(vec![unpack(lid(0), sym(1), 2, &[])], goto(4)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![aliased]), "is repeated");

    // Wrong destination count: not all fields transfer together.
    let wrong_count = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![unpack(lid(0), sym(2), 0, &[])], goto(3)),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![wrong_count]), "all fields transfer together");

    // Wrong destination type.
    let wrong_type = main_fn(
        label_locals(),
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![unpack(lid(0), sym(2), 0, &[3])], goto(3)),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![wrong_type]), "expected payload type");

    // Borrowed read parameter shell.
    let borrowed_locals = vec![
        param_local(Type::Enum(sym(2)), ParamMode::Read),
        local(Type::primitive(Primitive::String)),
    ];
    let borrowed = function(
        "show",
        50,
        vec![lid(0)],
        borrowed_locals,
        vec![
            block(vec![], dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![unpack(lid(0), sym(2), 0, &[1])], goto(3)),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
        Type::void(),
    );
    expect_invalid(
        &module(vec![borrowed]),
        "cannot unpack borrowed parameter local",
    );
}

#[test]
fn destination_aliasing_the_shell_is_rejected() {
    let locals = vec![
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
        local(Type::primitive(Primitive::String)),
    ];
    let function = main_fn(
        locals,
        vec![
            block(alloc_text(), dispatch(lid(0), sym(2), &[(0, 1), (1, 2)])),
            block(vec![unpack(lid(0), sym(2), 0, &[0])], goto(3)),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![function]), "aliases its object");
}

#[test]
fn derived_view_shell_unpack_is_rejected() {
    // The shell is a field-load view of a Holder local: unpacking it
    // would alias the holder's payload through the destination.
    let locals = vec![
        local(Type::Struct(sym(3))),
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
    ];
    let function = main_fn(
        locals,
        vec![
            block(
                vec![instruction(InstructionKind::FieldLoad {
                    dest: lid(1),
                    object: Operand::Local(lid(0)),
                    struct_symbol: sym(3),
                    field_index: 0,
                })],
                dispatch(lid(1), sym(2), &[(0, 1), (1, 2)]),
            ),
            block(vec![unpack(lid(1), sym(2), 0, &[2])], goto(3)),
            block(vec![unpack(lid(1), sym(2), 1, &[])], goto(3)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(&module(vec![function]), "enum unpack object");
}

#[test]
fn incomplete_construction_is_rejected_at_use() {
    // Dispatch itself is a use of the tag-bearing value.
    let rect_partial = vec![
        instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(1),
            variant_index: 1,
        }),
        instruction(InstructionKind::EnumFieldStore {
            object: lid(0),
            enum_symbol: sym(1),
            variant_index: 1,
            field_index: 0,
            value: Operand::Const(ConstValue::Float64(1.0)),
        }),
    ];
    let shape_locals = vec![
        local(Type::Enum(sym(1))),
        local(Type::primitive(Primitive::Float)),
        local(Type::primitive(Primitive::Float)),
    ];
    let dispatch_incomplete = main_fn(
        shape_locals.clone(),
        vec![
            block(
                rect_partial.clone(),
                dispatch(lid(0), sym(1), &[(0, 1), (1, 2), (2, 3)]),
            ),
            block(vec![], goto(4)),
            block(vec![], goto(4)),
            block(vec![], goto(4)),
            block(vec![], TerminatorKind::Return { value: None }),
        ],
    );
    expect_invalid(
        &module(vec![dispatch_incomplete]),
        "incompletely constructed enum local",
    );

    // Returning an incomplete enum.
    let incomplete_return = function(
        "make",
        50,
        Vec::new(),
        vec![local(Type::Enum(sym(2)))],
        vec![block(
            vec![instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(2),
                variant_index: 0,
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::Enum(sym(2)),
    );
    expect_invalid(
        &module(vec![incomplete_return]),
        "incompletely constructed enum local",
    );

    // Passing an incomplete enum to a call.
    let callee = function(
        "take_label",
        51,
        vec![lid(0)],
        vec![param_local(Type::Enum(sym(2)), ParamMode::Read)],
        vec![block(vec![], TerminatorKind::Return { value: None })],
        Type::void(),
    );
    let caller = main_fn(
        vec![local(Type::Enum(sym(2)))],
        vec![block(
            vec![
                instruction(InstructionKind::EnumAlloc {
                    dest: lid(0),
                    enum_symbol: sym(2),
                    variant_index: 0,
                }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: yom_mir::CallTarget::Function(sym(51)),
                    args: vec![Operand::Local(lid(0))],
                }),
            ],
            TerminatorKind::Return { value: None },
        )],
    );
    expect_invalid(
        &module(vec![caller, callee]),
        "incompletely constructed enum local",
    );
}

fn branch_const(then_block: usize, else_block: usize) -> TerminatorKind {
    TerminatorKind::Branch {
        condition: Operand::Const(ConstValue::Bool(true)),
        then_block: bid(then_block),
        else_block: bid(else_block),
    }
}

fn alloc_label(dest: usize, variant_index: usize) -> Vec<Instruction> {
    vec![instruction(InstructionKind::EnumAlloc {
        dest: lid(dest),
        enum_symbol: sym(2),
        variant_index,
    })]
}

fn alloc_complete_text(dest: usize, temp: usize) -> Vec<Instruction> {
    let mut instructions = alloc_label(dest, 0);
    instructions.push(instruction(InstructionKind::MakeString {
        dest: lid(temp),
        value: "hi".to_owned(),
    }));
    instructions.push(instruction(InstructionKind::EnumFieldStore {
        object: lid(dest),
        enum_symbol: sym(2),
        variant_index: 0,
        field_index: 0,
        value: Operand::Local(lid(temp)),
    }));
    instructions
}

/// Blocks 3..6 of a two-arm label dispatch on `object` whose Text
/// destination is local 1: dispatch, both unpack arms, return.
fn label_dispatch_tail(object: usize) -> Vec<BasicBlock> {
    vec![
        block(vec![], dispatch(lid(object), sym(2), &[(0, 4), (1, 5)])),
        block(
            vec![
                unpack(lid(object), sym(2), 0, &[1]),
                instruction(InstructionKind::Drop { local: lid(1) }),
            ],
            goto(6),
        ),
        block(vec![unpack(lid(object), sym(2), 1, &[])], goto(6)),
        block(vec![], TerminatorKind::Return { value: None }),
    ]
}

#[test]
fn complete_different_variant_join_verifies() {
    // Guard against false rejection: complete Text on one branch
    // and complete Blank on the other join, then dispatch/unpack.
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_complete_text(0, 2), goto(3)),
        block(alloc_label(0, 1), goto(3)),
    ];
    blocks.extend(label_dispatch_tail(0));
    expect_valid(&module(vec![main_fn(label_locals(), blocks)]));
}

#[test]
fn partially_incomplete_join_is_rejected_at_dispatch() {
    // F1: a Text with no payload store on one branch joined with a
    // complete Blank on the other must stay possibly-incomplete;
    // the variant disagreement at the join must not clear it.
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_label(0, 0), goto(3)),
        block(alloc_label(0, 1), goto(3)),
    ];
    blocks.extend(label_dispatch_tail(0));
    expect_invalid(
        &module(vec![main_fn(label_locals(), blocks)]),
        "incompletely constructed enum local",
    );

    // Same-variant merge: partial Text joined with complete Text.
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_label(0, 0), goto(3)),
        block(alloc_complete_text(0, 2), goto(3)),
    ];
    blocks.extend(label_dispatch_tail(0));
    expect_invalid(
        &module(vec![main_fn(label_locals(), blocks)]),
        "incompletely constructed enum local",
    );
}

#[test]
fn tracked_partial_joined_with_untracked_is_rejected() {
    // F1: tracked-partial on one branch, an untracked call result
    // on the other. The untracked side contributes all-complete,
    // so the tracked side's incompleteness must survive the join.
    let callee = function(
        "make_blank",
        51,
        Vec::new(),
        vec![local(Type::Enum(sym(2)))],
        vec![block(
            alloc_label(0, 1),
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::Enum(sym(2)),
    );
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_label(0, 0), goto(3)),
        block(
            vec![instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: yom_mir::CallTarget::Function(sym(51)),
                args: vec![],
            })],
            goto(3),
        ),
    ];
    blocks.extend(label_dispatch_tail(0));
    expect_invalid(
        &module(vec![main_fn(label_locals(), blocks), callee.clone()]),
        "incompletely constructed enum local",
    );

    // Same merge against an untracked read parameter moved in.
    let locals = vec![
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
        local(Type::primitive(Primitive::String)),
        param_local(Type::Enum(sym(2)), ParamMode::Read),
    ];
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_label(0, 0), goto(3)),
        block(
            vec![instruction(InstructionKind::Move {
                dest: lid(0),
                source: lid(3),
            })],
            goto(3),
        ),
    ];
    blocks.extend(label_dispatch_tail(0));
    let function = function("show", 50, vec![lid(3)], locals, blocks, Type::void());
    expect_invalid(
        &module(vec![function]),
        "incompletely constructed enum local",
    );

    // Positive counterpart: a tracked complete Text joined with an
    // untracked call result is complete on every path and verifies.
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(alloc_complete_text(0, 2), goto(3)),
        block(
            vec![instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: yom_mir::CallTarget::Function(sym(51)),
                args: vec![],
            })],
            goto(3),
        ),
    ];
    blocks.extend(label_dispatch_tail(0));
    expect_valid(&module(vec![main_fn(label_locals(), blocks), callee]));
}

#[test]
fn loop_back_edge_partial_is_rejected_and_complete_loop_verifies() {
    // F1 loop case: the back edge carries a partial Text into the
    // loop-head join with the complete Blank entry value.
    let loop_blocks = |partial: bool| {
        let back_edge = if partial {
            alloc_label(0, 0)
        } else {
            alloc_complete_text(0, 2)
        };
        vec![
            block(alloc_label(0, 1), goto(1)),
            block(vec![], branch_const(2, 3)),
            block(back_edge, goto(1)),
            block(vec![], dispatch(lid(0), sym(2), &[(0, 4), (1, 5)])),
            block(
                vec![
                    unpack(lid(0), sym(2), 0, &[1]),
                    instruction(InstructionKind::Drop { local: lid(1) }),
                ],
                goto(6),
            ),
            block(vec![unpack(lid(0), sym(2), 1, &[])], goto(6)),
            block(vec![], TerminatorKind::Return { value: None }),
        ]
    };
    expect_invalid(
        &module(vec![main_fn(label_locals(), loop_blocks(true))]),
        "incompletely constructed enum local",
    );
    // Completing the payload on the back edge verifies: no false
    // rejection of complete values around the loop.
    expect_valid(&module(vec![main_fn(label_locals(), loop_blocks(false))]));
}

#[test]
fn copy_and_move_preserve_partial_through_join() {
    // F1 copy/move paths: the tracked flags travel with the value
    // into a second local, which then joins with a complete Blank.
    let locals = vec![
        local(Type::Enum(sym(2))),
        local(Type::primitive(Primitive::String)),
        local(Type::primitive(Primitive::String)),
        local(Type::Enum(sym(2))),
    ];
    for move_not_copy in [false, true] {
        let transfer = if move_not_copy {
            InstructionKind::Move {
                dest: lid(3),
                source: lid(0),
            }
        } else {
            InstructionKind::Copy {
                dest: lid(3),
                source: Operand::Local(lid(0)),
            }
        };
        let mut partial_transfer = alloc_label(0, 0);
        partial_transfer.push(instruction(transfer));
        let mut blocks = vec![
            block(vec![], branch_const(1, 2)),
            block(partial_transfer, goto(3)),
            block(alloc_label(3, 1), goto(3)),
        ];
        blocks.extend(label_dispatch_tail(3));
        expect_invalid(
            &module(vec![main_fn(locals.clone(), blocks)]),
            "incompletely constructed enum local",
        );
    }
}
