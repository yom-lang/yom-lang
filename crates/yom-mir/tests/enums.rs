//! P3.06 MIR verifier tests: hand-built enum metadata and instructions.
//! Valid modules verify; malformed metadata/instructions are rejected
//! with `E9000` and never executed.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, CallTarget, ConstValue, EnumEdge, Instruction, InstructionKind, LocalId,
    MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule, MirStruct, MirVariant,
    Operand, ParamMode, Terminator, TerminatorKind, verify_module,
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
fn local(ty: Type, is_borrowed: bool) -> MirLocal {
    MirLocal {
        ty,
        name: "local".to_owned(),
        span: Some(sp()),
        mutable: !is_borrowed,
        is_param: false,
        is_borrowed,
        param_mode: ParamMode::Read,
    }
}
fn block(instructions: Vec<Instruction>) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator {
            kind: TerminatorKind::Return { value: None },
            span: sp(),
        },
        span: sp(),
    }
}
fn main_fn(locals: Vec<MirLocal>, instructions: Vec<Instruction>) -> MirFunction {
    MirFunction {
        symbol: Some(sym(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals,
        blocks: vec![block(instructions)],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}
fn module(enums: Vec<MirEnum>, structs: Vec<MirStruct>, function: MirFunction) -> MirModule {
    MirModule {
        structs,
        enums,
        functions: vec![function],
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
fn empty_main() -> MirFunction {
    main_fn(vec![local(Type::int(), false)], vec![])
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

#[test]
fn valid_enum_metadata_and_instructions_verify() {
    let function = main_fn(
        vec![
            local(Type::Enum(sym(0)), false),
            local(Type::Enum(sym(1)), false),
            local(Type::primitive(Primitive::String), false),
            local(Type::Enum(sym(2)), false),
        ],
        vec![
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(0),
                variant_index: 1,
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(1),
                enum_symbol: sym(1),
                variant_index: 1,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(1),
                enum_symbol: sym(1),
                variant_index: 1,
                field_index: 0,
                value: Operand::Const(ConstValue::Float64(2.0)),
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(1),
                enum_symbol: sym(1),
                variant_index: 1,
                field_index: 1,
                value: Operand::Const(ConstValue::Float64(3.0)),
            }),
            instruction(InstructionKind::MakeString {
                dest: lid(2),
                value: "hi".to_owned(),
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(3),
                enum_symbol: sym(2),
                variant_index: 0,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(3),
                enum_symbol: sym(2),
                variant_index: 0,
                field_index: 0,
                value: Operand::Local(lid(2)),
            }),
            instruction(InstructionKind::Drop { local: lid(3) }),
            instruction(InstructionKind::Drop { local: lid(1) }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    let module = module(
        vec![color_enum(), shape_enum(), label_enum()],
        vec![],
        function,
    );
    assert!(
        verify_module(&module).is_ok(),
        "{:?}",
        verify_module(&module).err()
    );
}

#[test]
fn empty_and_duplicate_variants_are_rejected() {
    let mut empty = color_enum();
    empty.variants.clear();
    expect_invalid(
        &module(vec![empty], vec![], empty_main()),
        "has no variants",
    );

    let mut dup_name = color_enum();
    dup_name.variants[1].name = "Red".to_owned();
    expect_invalid(
        &module(vec![dup_name], vec![], empty_main()),
        "duplicate variant",
    );

    let mut dup_disc = color_enum();
    dup_disc.variants[2].discriminant = 1;
    expect_invalid(
        &module(vec![dup_disc], vec![], empty_main()),
        "duplicate discriminant",
    );
}

#[test]
fn layout_mismatches_are_rejected() {
    // Field overlapping the tag at offset 0.
    let mut overlapping_tag = shape_enum();
    overlapping_tag.variants[0].payload[0].offset = 0;
    expect_invalid(
        &module(vec![overlapping_tag], vec![], empty_main()),
        "overlaps the discriminant tag",
    );

    // Misaligned field (u32 payload at offset 10).
    let mut misaligned = shape_enum();
    misaligned.variants[0].payload[0] = field(Type::primitive(Primitive::U32), 10);
    expect_invalid(
        &module(vec![misaligned], vec![], empty_main()),
        "is not aligned",
    );

    // Overlapping payload fields within one variant.
    let mut overlap = shape_enum();
    overlap.variants[1].payload[1].offset = 8;
    expect_invalid(
        &module(vec![overlap], vec![], empty_main()),
        "fields 0 and 1 overlap",
    );

    // Field out of bounds.
    let mut oob = shape_enum();
    oob.variants[0].payload[0].offset = 24;
    expect_invalid(
        &module(vec![oob], vec![], empty_main()),
        "exceeds layout size",
    );

    // Wrong payload offset.
    let mut wrong_offset = shape_enum();
    wrong_offset.payload_offset = 4;
    expect_invalid(
        &module(vec![wrong_offset], vec![], empty_main()),
        "payload offset",
    );

    // Undersized layout.
    let mut undersized = shape_enum();
    undersized.layout = Layout { size: 8, align: 8 };
    expect_invalid(
        &module(vec![undersized], vec![], empty_main()),
        "undersized",
    );

    // Wrong alignment.
    let mut wrong_align = shape_enum();
    wrong_align.layout = Layout { size: 24, align: 4 };
    expect_invalid(
        &module(vec![wrong_align], vec![], empty_main()),
        "alignment",
    );

    // Wrong copyable flag (string payload is not Copy).
    let mut wrong_copyable = label_enum();
    wrong_copyable.copyable = true;
    expect_invalid(
        &module(vec![wrong_copyable], vec![], empty_main()),
        "copyable",
    );

    // Unknown payload type.
    let mut unknown = shape_enum();
    unknown.variants[0].payload[0] = field(Type::Struct(sym(99)), 8);
    expect_invalid(
        &module(vec![unknown], vec![], empty_main()),
        "has invalid type or layout",
    );
}

#[test]
fn enum_cycles_are_rejected() {
    // Self-recursive enum.
    let recursive = MirEnum {
        symbol: sym(9),
        name: "Node".to_owned(),
        variants: vec![MirVariant {
            name: "Branch".to_owned(),
            discriminant: 0,
            payload: vec![field(Type::Enum(sym(9)), 8)],
        }],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    };
    expect_invalid(
        &module(vec![recursive], vec![], empty_main()),
        "recursive by-value payload cycle",
    );

    // Cross-kind struct/enum cycle.
    let structure = MirStruct {
        symbol: sym(8),
        name: "S".to_owned(),
        fields: vec![MirField {
            name: "e".to_owned(),
            ty: Type::Enum(sym(7)),
            offset: 0,
        }],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    };
    let enumeration = MirEnum {
        symbol: sym(7),
        name: "E".to_owned(),
        variants: vec![MirVariant {
            name: "V".to_owned(),
            discriminant: 0,
            payload: vec![field(Type::Struct(sym(8)), 8)],
        }],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    };
    expect_invalid(
        &module(vec![enumeration], vec![structure], empty_main()),
        "cycle",
    );
}

#[test]
fn invalid_enum_instructions_are_rejected() {
    // Unknown enum symbol.
    let unknown_symbol = main_fn(
        vec![local(Type::Enum(sym(0)), false)],
        vec![instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(99),
            variant_index: 0,
        })],
    );
    expect_invalid(
        &module(vec![color_enum()], vec![], unknown_symbol),
        "unknown symbol",
    );

    // Variant index out of range.
    let bad_variant = main_fn(
        vec![local(Type::Enum(sym(0)), false)],
        vec![instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(0),
            variant_index: 9,
        })],
    );
    expect_invalid(
        &module(vec![color_enum()], vec![], bad_variant),
        "unknown variant index",
    );

    // Wrong destination type.
    let wrong_dest = main_fn(
        vec![local(Type::primitive(Primitive::String), false)],
        vec![instruction(InstructionKind::EnumAlloc {
            dest: lid(0),
            enum_symbol: sym(0),
            variant_index: 0,
        })],
    );
    expect_invalid(
        &module(vec![color_enum()], vec![], wrong_dest),
        "enum allocation destination",
    );

    // Unknown payload field.
    let bad_field = main_fn(
        vec![local(Type::Enum(sym(1)), false)],
        vec![
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(1),
                variant_index: 0,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(1),
                variant_index: 0,
                field_index: 5,
                value: Operand::Const(ConstValue::Float64(1.0)),
            }),
        ],
    );
    expect_invalid(
        &module(vec![shape_enum()], vec![], bad_field),
        "unknown enum/variant/field",
    );

    // Payload type mismatch.
    let bad_type = main_fn(
        vec![local(Type::Enum(sym(1)), false)],
        vec![
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(1),
                variant_index: 0,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(1),
                variant_index: 0,
                field_index: 0,
                value: Operand::Const(ConstValue::Int(1)),
            }),
        ],
    );
    expect_invalid(
        &module(vec![shape_enum()], vec![], bad_type),
        "does not match expected type",
    );
}

#[test]
fn derived_view_stored_into_enum_payload_is_rejected() {
    let holder = MirStruct {
        symbol: sym(3),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "s".to_owned(),
            ty: Type::primitive(Primitive::String),
            offset: 0,
        }],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    };
    let function = main_fn(
        vec![
            local(Type::Struct(sym(3)), false),
            // Forged plain local (not `is_borrowed`): only the P3.03
            // provenance analysis can reject storing it, isolating the
            // derived-view rule from the structural borrowed-store check.
            local(Type::primitive(Primitive::String), false),
            local(Type::Enum(sym(2)), false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![
            instruction(InstructionKind::StructAlloc {
                dest: lid(0),
                struct_symbol: sym(3),
            }),
            instruction(InstructionKind::MakeString {
                dest: lid(3),
                value: "x".to_owned(),
            }),
            instruction(InstructionKind::FieldStore {
                object: lid(0),
                struct_symbol: sym(3),
                field_index: 0,
                value: Operand::Local(lid(3)),
            }),
            instruction(InstructionKind::FieldLoad {
                dest: lid(1),
                object: Operand::Local(lid(0)),
                struct_symbol: sym(3),
                field_index: 0,
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(2),
                enum_symbol: sym(2),
                variant_index: 0,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(2),
                enum_symbol: sym(2),
                variant_index: 0,
                field_index: 0,
                value: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::Drop { local: lid(2) }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    let diagnostics =
        verify_module(&module(vec![label_enum()], vec![holder], function)).expect_err("rejected");
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_MIR
                && diagnostic
                    .message
                    .contains("use of expired borrowed projection")
                && diagnostic.message.contains("in enum field store value")
                && diagnostic
                    .message
                    .contains("consuming or replacing a derived handle")
        }),
        "expected isolated P3.03 derived-view rejection, got {diagnostics:?}"
    );
}

// ---------------------------------------------------------------------------
// B1: the verifier tracks each enum local's active variant.
// ---------------------------------------------------------------------------

fn e_enum() -> MirEnum {
    // Reviewer-repro enum: A(string) discriminant 0, B(buffer) discriminant 1.
    MirEnum {
        symbol: sym(4),
        name: "E".to_owned(),
        variants: vec![
            MirVariant {
                name: "A".to_owned(),
                discriminant: 0,
                payload: vec![field(Type::primitive(Primitive::String), 8)],
            },
            MirVariant {
                name: "B".to_owned(),
                discriminant: 1,
                payload: vec![field(Type::primitive(Primitive::Buffer), 8)],
            },
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn block_with(instructions: Vec<Instruction>, kind: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator { kind, span: sp() },
        span: sp(),
    }
}

fn func(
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

#[test]
fn enum_field_store_variant_mismatch_is_rejected() {
    // Reviewer repro: allocate B (buffer), store through A (string).
    let function = main_fn(
        vec![
            local(Type::Enum(sym(4)), false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![
            instruction(InstructionKind::MakeString {
                dest: lid(1),
                value: "x".to_owned(),
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(4),
                variant_index: 1,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(4),
                variant_index: 0,
                field_index: 0,
                value: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    expect_invalid(
        &module(vec![e_enum()], vec![], function),
        "does not match active variant 1",
    );

    // Reverse direction: allocate A (string), store a buffer through B.
    let function = main_fn(
        vec![
            local(Type::Enum(sym(4)), false),
            local(Type::primitive(Primitive::Buffer), false),
        ],
        vec![
            instruction(InstructionKind::Call {
                dest: Some(lid(1)),
                target: yom_hir::CallTarget::BufferNew,
                args: vec![],
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(4),
                variant_index: 0,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(4),
                variant_index: 1,
                field_index: 0,
                value: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    expect_invalid(
        &module(vec![e_enum()], vec![], function),
        "does not match active variant 0",
    );

    // Blank/string leak shape: allocate the unit variant, store a string
    // through the payload variant (descriptor would never drop it).
    let function = main_fn(
        vec![
            local(Type::Enum(sym(2)), false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![
            instruction(InstructionKind::MakeString {
                dest: lid(1),
                value: "leaked".to_owned(),
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(2),
                variant_index: 1,
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(2),
                variant_index: 0,
                field_index: 0,
                value: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    expect_invalid(
        &module(vec![label_enum()], vec![], function),
        "does not match active variant 1",
    );
}

#[test]
fn enum_variant_propagates_through_move_copy_and_clone() {
    let function = main_fn(
        vec![
            local(Type::Enum(sym(1)), false),
            local(Type::Enum(sym(1)), false),
            local(Type::Enum(sym(1)), false),
            local(Type::Enum(sym(1)), false),
        ],
        vec![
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
                value: Operand::Const(ConstValue::Float64(2.0)),
            }),
            instruction(InstructionKind::Move {
                dest: lid(1),
                source: lid(0),
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(1),
                enum_symbol: sym(1),
                variant_index: 1,
                field_index: 1,
                value: Operand::Const(ConstValue::Float64(3.0)),
            }),
            instruction(InstructionKind::Copy {
                dest: lid(2),
                source: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(2),
                enum_symbol: sym(1),
                variant_index: 1,
                field_index: 0,
                value: Operand::Const(ConstValue::Float64(4.0)),
            }),
            instruction(InstructionKind::Clone {
                dest: lid(3),
                source: Operand::Local(lid(2)),
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(3),
                enum_symbol: sym(1),
                variant_index: 1,
                field_index: 1,
                value: Operand::Const(ConstValue::Float64(5.0)),
            }),
            instruction(InstructionKind::Drop { local: lid(3) }),
            instruction(InstructionKind::Drop { local: lid(2) }),
            instruction(InstructionKind::Drop { local: lid(1) }),
        ],
    );
    let module = module(vec![shape_enum()], vec![], function);
    assert!(
        verify_module(&module).is_ok(),
        "{:?}",
        verify_module(&module).err()
    );
}

#[test]
fn enum_variant_branch_joins_require_agreement() {
    let shape_ty = Type::Enum(sym(1));
    let branchy = |second_variant: usize, store_variant: usize| {
        let bid = |index: usize| yom_mir::BlockId::from_index(index);
        func(
            "main",
            0,
            vec![],
            vec![local(shape_ty, false), local(Type::bool(), false)],
            vec![
                block_with(
                    vec![instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(true),
                    })],
                    TerminatorKind::Branch {
                        condition: Operand::Local(lid(1)),
                        then_block: bid(1),
                        else_block: bid(2),
                    },
                ),
                block_with(
                    vec![instruction(InstructionKind::EnumAlloc {
                        dest: lid(0),
                        enum_symbol: sym(1),
                        variant_index: 0,
                    })],
                    TerminatorKind::Goto { target: bid(3) },
                ),
                block_with(
                    vec![instruction(InstructionKind::EnumAlloc {
                        dest: lid(0),
                        enum_symbol: sym(1),
                        variant_index: second_variant,
                    })],
                    TerminatorKind::Goto { target: bid(3) },
                ),
                block_with(
                    vec![
                        instruction(InstructionKind::EnumFieldStore {
                            object: lid(0),
                            enum_symbol: sym(1),
                            variant_index: store_variant,
                            field_index: 0,
                            value: Operand::Const(ConstValue::Float64(1.0)),
                        }),
                        instruction(InstructionKind::Drop { local: lid(0) }),
                    ],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        )
    };
    // Same variant on both branches: the join knows the active variant.
    let agree = module(vec![shape_enum()], vec![], branchy(0, 0));
    assert!(
        verify_module(&agree).is_ok(),
        "{:?}",
        verify_module(&agree).err()
    );
    // Differing branch variants: the join is unknown, the store rejects.
    let disagree = module(vec![shape_enum()], vec![], branchy(1, 0));
    expect_invalid(&disagree, "no known active variant");
}

#[test]
fn enum_variant_invalidated_by_mut_call_argument() {
    // After an exclusive (`mut`) call argument the callee may have
    // replaced the slot, so the active variant is unknown again and a
    // further `EnumFieldStore` rejects.
    let label_ty = Type::Enum(sym(2));
    let callee = func(
        "sink",
        70,
        vec![lid(0)],
        vec![param_local(label_ty, ParamMode::Mut)],
        vec![block(vec![])],
        Type::void(),
    );
    let main = main_fn(
        vec![
            local(label_ty, false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![
            instruction(InstructionKind::MakeString {
                dest: lid(1),
                value: "x".to_owned(),
            }),
            instruction(InstructionKind::EnumAlloc {
                dest: lid(0),
                enum_symbol: sym(2),
                variant_index: 0,
            }),
            instruction(InstructionKind::BorrowMut {
                arg_index: 0,
                local: lid(0),
            }),
            instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(sym(70)),
                args: vec![Operand::Local(lid(0))],
            }),
            instruction(InstructionKind::EndBorrow {
                arg_index: 0,
                local: lid(0),
            }),
            instruction(InstructionKind::EnumFieldStore {
                object: lid(0),
                enum_symbol: sym(2),
                variant_index: 0,
                field_index: 0,
                value: Operand::Local(lid(1)),
            }),
            instruction(InstructionKind::Drop { local: lid(0) }),
        ],
    );
    let module = MirModule {
        structs: vec![],
        enums: vec![label_enum()],
        functions: vec![callee, main],
        tests: vec![],
    };
    expect_invalid(&module, "no known active variant");
}

#[test]
fn oversized_enum_metadata_is_rejected() {
    let mut oversized = color_enum();
    oversized.layout = Layout {
        size: yom_types::MAX_AGGREGATE_BYTES + 8,
        align: 4,
    };
    expect_invalid(
        &module(vec![oversized], vec![], empty_main()),
        "exceeds the Phase 2 limit",
    );
}

// ---------------------------------------------------------------------------
// P3.02/P3.04/P3.05 integration with enum handles.
// ---------------------------------------------------------------------------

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

#[test]
fn lowered_enum_calls_carry_borrow_markers() {
    let source = concat!(
        "enum Color:\n",
        "    Red\n",
        "    Green\n",
        "    Blue\n",
        "fn rank(c: Color) -> int:\n",
        "    return 1\n",
        "fn repaint(mut c: Color) -> int:\n",
        "    c = Color.Blue\n",
        "    return 2\n",
        "fn main():\n",
        "    var c = Color.Red\n",
        "    print(rank(c))\n",
        "    print(repaint(mut c))\n",
    );
    let module = lower_source(source);
    assert!(
        verify_module(&module).is_ok(),
        "{:?}",
        verify_module(&module).err()
    );
    let symbol_of = |name: &str| {
        module
            .functions
            .iter()
            .find(|function| function.name == name)
            .and_then(|function| function.symbol)
            .expect("function symbol")
    };
    let (rank_sym, repaint_sym) = (symbol_of("rank"), symbol_of("repaint"));
    let main = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    let mut saw_borrow = false;
    let mut saw_borrow_mut = false;
    for block in &main.blocks {
        for (index, instr) in block.instructions.iter().enumerate() {
            let InstructionKind::Call {
                target: CallTarget::Function(callee),
                ..
            } = &instr.kind
            else {
                continue;
            };
            let previous = index
                .checked_sub(1)
                .and_then(|i| block.instructions.get(i))
                .map(|instr| &instr.kind);
            if *callee == rank_sym {
                assert!(
                    matches!(previous, Some(InstructionKind::Borrow { .. })),
                    "read enum argument carries Borrow, got {previous:?}"
                );
                saw_borrow = true;
            }
            if *callee == repaint_sym {
                assert!(
                    matches!(previous, Some(InstructionKind::BorrowMut { .. })),
                    "mut enum argument carries BorrowMut, got {previous:?}"
                );
                saw_borrow_mut = true;
            }
        }
    }
    assert!(saw_borrow && saw_borrow_mut, "enum markers present");

    // Removing the read marker is structural `E9000`, never executed.
    let mut broken = module.clone();
    let broken_main = broken
        .functions
        .iter_mut()
        .find(|function| function.name == "main")
        .expect("main");
    for block in &mut broken_main.blocks {
        if let Some(pos) = block
            .instructions
            .iter()
            .position(|instr| matches!(instr.kind, InstructionKind::Borrow { .. }))
        {
            block.instructions.remove(pos);
            break;
        }
    }
    expect_invalid(&broken, "borrow marker");
}

#[test]
fn enum_same_call_alias_is_rejected_p304() {
    let holder_ty = Type::Struct(sym(3));
    let label_ty = Type::Enum(sym(2));
    // f(view: Label, mut holder: Holder) — the view aliases the holder root.
    let f = func(
        "f",
        60,
        vec![lid(0), lid(1)],
        vec![
            param_local(label_ty, ParamMode::Read),
            param_local(holder_ty, ParamMode::Mut),
        ],
        vec![block(vec![])],
        Type::void(),
    );
    let build = |mut_holder: usize| {
        let mut instructions = vec![
            instruction(InstructionKind::StructAlloc {
                dest: lid(0),
                struct_symbol: sym(3),
            }),
            instruction(InstructionKind::StructAlloc {
                dest: lid(2),
                struct_symbol: sym(3),
            }),
            instruction(InstructionKind::FieldLoad {
                dest: lid(1),
                object: Operand::Local(lid(0)),
                struct_symbol: sym(3),
                field_index: 0,
            }),
            instruction(InstructionKind::Borrow {
                arg_index: 0,
                local: lid(1),
            }),
            instruction(InstructionKind::BorrowMut {
                arg_index: 1,
                local: lid(mut_holder),
            }),
            instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(sym(60)),
                args: vec![Operand::Local(lid(1)), Operand::Local(lid(mut_holder))],
            }),
            instruction(InstructionKind::EndBorrow {
                arg_index: 1,
                local: lid(mut_holder),
            }),
            instruction(InstructionKind::EndBorrow {
                arg_index: 0,
                local: lid(1),
            }),
        ];
        if mut_holder == 2 {
            instructions.push(instruction(InstructionKind::Drop { local: lid(2) }));
        }
        instructions.push(instruction(InstructionKind::Drop { local: lid(0) }));
        MirModule {
            structs: vec![holder_struct()],
            enums: vec![label_enum()],
            functions: vec![
                f.clone(),
                main_fn(
                    vec![
                        local(holder_ty, false),
                        local(label_ty, true),
                        local(holder_ty, false),
                    ],
                    instructions,
                ),
            ],
            tests: vec![],
        }
    };
    // View + its own owner as the exclusive argument: alias rejection.
    expect_invalid(&build(0), "conflicting exclusive call arguments");
    // View + a disjoint holder: valid.
    let disjoint = build(2);
    assert!(
        verify_module(&disjoint).is_ok(),
        "{:?}",
        verify_module(&disjoint).err()
    );
}

#[test]
fn enum_borrow_escapes_are_rejected_p305() {
    let holder_ty = Type::Struct(sym(3));
    let label_ty = Type::Enum(sym(2));
    // Returning a derived enum view loaded from a parameter escapes.
    let returning_view = func(
        "escape",
        61,
        vec![lid(0)],
        vec![
            param_local(holder_ty, ParamMode::Read),
            local(label_ty, false),
        ],
        vec![block_with(
            vec![instruction(InstructionKind::FieldLoad {
                dest: lid(1),
                object: Operand::Local(lid(0)),
                struct_symbol: sym(3),
                field_index: 0,
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(1))),
            },
        )],
        label_ty,
    );
    expect_invalid(
        &MirModule {
            structs: vec![holder_struct()],
            enums: vec![label_enum()],
            functions: vec![returning_view],
            tests: vec![],
        },
        "escapes in return value",
    );

    // Moving a derived view into a `mut` out-parameter escapes at return.
    let mut_escape = func(
        "escape_mut",
        62,
        vec![lid(0), lid(1)],
        vec![
            param_local(holder_ty, ParamMode::Read),
            param_local(label_ty, ParamMode::Mut),
            local(label_ty, false),
        ],
        vec![block(vec![
            instruction(InstructionKind::FieldLoad {
                dest: lid(2),
                object: Operand::Local(lid(0)),
                struct_symbol: sym(3),
                field_index: 0,
            }),
            instruction(InstructionKind::Move {
                dest: lid(1),
                source: lid(2),
            }),
        ])],
        Type::void(),
    );
    expect_invalid(
        &MirModule {
            structs: vec![holder_struct()],
            enums: vec![label_enum()],
            functions: vec![mut_escape],
            tests: vec![],
        },
        "holds a derived borrowed view at return",
    );

    // Positives: returning a freshly constructed enum, and assigning a
    // fresh enum into a `mut` parameter, are owned and valid.
    let fresh_return = func(
        "fresh",
        63,
        vec![],
        vec![
            local(label_ty, false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![block_with(
            vec![
                instruction(InstructionKind::EnumAlloc {
                    dest: lid(0),
                    enum_symbol: sym(2),
                    variant_index: 0,
                }),
                instruction(InstructionKind::MakeString {
                    dest: lid(1),
                    value: "x".to_owned(),
                }),
                instruction(InstructionKind::EnumFieldStore {
                    object: lid(0),
                    enum_symbol: sym(2),
                    variant_index: 0,
                    field_index: 0,
                    value: Operand::Local(lid(1)),
                }),
            ],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        label_ty,
    );
    let fresh_mut = func(
        "assign_fresh",
        64,
        vec![lid(0)],
        vec![
            param_local(label_ty, ParamMode::Mut),
            local(label_ty, false),
        ],
        vec![block(vec![
            instruction(InstructionKind::EnumAlloc {
                dest: lid(1),
                enum_symbol: sym(2),
                variant_index: 1,
            }),
            instruction(InstructionKind::Move {
                dest: lid(0),
                source: lid(1),
            }),
        ])],
        Type::void(),
    );
    let module = MirModule {
        structs: vec![holder_struct()],
        enums: vec![label_enum()],
        functions: vec![fresh_return, fresh_mut],
        tests: vec![],
    };
    assert!(
        verify_module(&module).is_ok(),
        "{:?}",
        verify_module(&module).err()
    );
}

#[test]
fn stale_refinement_after_join_is_rejected() {
    // F1: Text and Blank arms join (known variant becomes unknown),
    // the dispatch refines the Text edge, and then replacing the
    // shell slot with a Blank value on that edge must clear the
    // refinement before the Text unpack — the unpack is rejected
    // against the replacement's known variant, not the stale one.
    let label_ty = Type::Enum(sym(2));
    let string_ty = Type::primitive(Primitive::String);
    let function = func(
        "joined",
        65,
        vec![],
        vec![
            local(label_ty, false),
            local(string_ty, false),
            local(label_ty, false),
            local(string_ty, false),
        ],
        vec![
            block_with(
                vec![],
                TerminatorKind::Branch {
                    condition: Operand::Const(ConstValue::Bool(true)),
                    then_block: bid(1),
                    else_block: bid(2),
                },
            ),
            block_with(
                vec![
                    instruction(InstructionKind::EnumAlloc {
                        dest: lid(0),
                        enum_symbol: sym(2),
                        variant_index: 0,
                    }),
                    instruction(InstructionKind::MakeString {
                        dest: lid(1),
                        value: "hi".to_owned(),
                    }),
                    instruction(InstructionKind::EnumFieldStore {
                        object: lid(0),
                        enum_symbol: sym(2),
                        variant_index: 0,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    instruction(InstructionKind::EnumAlloc {
                        dest: lid(2),
                        enum_symbol: sym(2),
                        variant_index: 1,
                    }),
                ],
                TerminatorKind::Goto { target: bid(3) },
            ),
            block_with(
                vec![
                    instruction(InstructionKind::EnumAlloc {
                        dest: lid(0),
                        enum_symbol: sym(2),
                        variant_index: 1,
                    }),
                    instruction(InstructionKind::EnumAlloc {
                        dest: lid(2),
                        enum_symbol: sym(2),
                        variant_index: 1,
                    }),
                ],
                TerminatorKind::Goto { target: bid(3) },
            ),
            block_with(
                vec![],
                TerminatorKind::EnumDispatch {
                    object: Operand::Local(lid(0)),
                    enum_symbol: sym(2),
                    edges: vec![
                        EnumEdge {
                            variant_index: 0,
                            target: bid(4),
                        },
                        EnumEdge {
                            variant_index: 1,
                            target: bid(5),
                        },
                    ],
                },
            ),
            block_with(
                vec![
                    instruction(InstructionKind::Move {
                        dest: lid(0),
                        source: lid(2),
                    }),
                    instruction(InstructionKind::EnumUnpack {
                        object: lid(0),
                        enum_symbol: sym(2),
                        variant_index: 0,
                        dests: vec![lid(3)],
                    }),
                ],
                TerminatorKind::Goto { target: bid(6) },
            ),
            block_with(
                vec![instruction(InstructionKind::EnumUnpack {
                    object: lid(0),
                    enum_symbol: sym(2),
                    variant_index: 1,
                    dests: vec![],
                })],
                TerminatorKind::Goto { target: bid(6) },
            ),
            block_with(vec![], TerminatorKind::Return { value: None }),
        ],
        Type::void(),
    );
    expect_invalid(
        &module(vec![label_enum()], vec![], function),
        "does not match active variant 1",
    );
}
