//! Ownership checks for scoped loop borrows (ADR-041).

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, CallTarget, Instruction, InstructionKind, LocalId, MirFunction, MirLocal,
    MirModule, Operand, ParamMode, Terminator, TerminatorKind,
};
use yom_ownership::validate_module;
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::Type;

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn local(ty: Type, name: &str, mutable: bool) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn borrowed(ty: Type, name: &str, mutable: bool) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable,
        is_param: false,
        is_borrowed: true,
        param_mode: ParamMode::Read,
    }
}

fn param(ty: Type, name: &str, mode: ParamMode) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: mode.is_exclusive(),
        is_param: true,
        is_borrowed: false,
        param_mode: mode,
    }
}

fn function(
    name: &str,
    symbol: usize,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    instructions: Vec<Instruction>,
    return_type: Type,
    return_value: Option<Operand>,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(symbol)),
        name: name.to_owned(),
        params,
        locals,
        blocks: vec![BasicBlock {
            instructions,
            terminator: Terminator {
                kind: TerminatorKind::Return {
                    value: return_value,
                },
                span: sp(),
            },
            span: sp(),
        }],
        return_type,
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

fn module(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        enums: Vec::new(),
        structs: Vec::new(),
        functions,
        tests: Vec::new(),
    }
}

fn helper_bump() -> MirFunction {
    function(
        "bump",
        1,
        vec![lid(0)],
        vec![param(Type::int(), "n", ParamMode::Mut)],
        Vec::new(),
        Type::void(),
        None,
    )
}

fn helper_consume() -> MirFunction {
    function(
        "consume",
        2,
        vec![lid(0)],
        vec![param(
            Type::primitive(yom_types::Primitive::String),
            "s",
            ParamMode::Take,
        )],
        Vec::new(),
        Type::void(),
        None,
    )
}

#[test]
fn mutable_loop_binding_can_be_passed_to_mut_parameter() {
    let main = function(
        "main",
        0,
        Vec::new(),
        vec![borrowed(Type::int(), "x", true)],
        vec![
            instruction(InstructionKind::Const {
                dest: lid(0),
                value: yom_types::ConstValue::Int(1),
            }),
            instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(1)),
                args: vec![Operand::Local(lid(0))],
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![main, helper_bump()]));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn immutable_borrowed_binding_cannot_be_passed_to_mut_parameter() {
    let main = function(
        "main",
        0,
        Vec::new(),
        vec![borrowed(Type::int(), "x", false)],
        vec![
            instruction(InstructionKind::Const {
                dest: lid(0),
                value: yom_types::ConstValue::Int(1),
            }),
            instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(1)),
                args: vec![Operand::Local(lid(0))],
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![main, helper_bump()]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_CALL),
        "{diagnostics:?}"
    );
}

#[test]
fn borrowed_loop_binding_cannot_move_take_or_return() {
    let moved = function(
        "main",
        0,
        Vec::new(),
        vec![
            borrowed(Type::primitive(yom_types::Primitive::String), "s", false),
            local(Type::primitive(yom_types::Primitive::String), "other", true),
        ],
        vec![instruction(InstructionKind::Move {
            dest: lid(1),
            source: lid(0),
        })],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![moved, helper_consume()]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );

    let taken = function(
        "main",
        0,
        Vec::new(),
        vec![borrowed(
            Type::primitive(yom_types::Primitive::String),
            "s",
            false,
        )],
        vec![instruction(InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(SymbolId::from_index(2)),
            args: vec![Operand::Local(lid(0))],
        })],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![taken, helper_consume()]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );

    let returned = function(
        "f",
        0,
        Vec::new(),
        vec![borrowed(
            Type::primitive(yom_types::Primitive::String),
            "s",
            false,
        )],
        Vec::new(),
        Type::primitive(yom_types::Primitive::String),
        Some(Operand::Local(lid(0))),
    );
    let diagnostics = validate_module(&module(vec![returned]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );
}

fn branch_function(
    locals: Vec<MirLocal>,
    head: Vec<Instruction>,
    body: Vec<Instruction>,
    return_type: Type,
    return_value: Option<Operand>,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals,
        blocks: vec![
            BasicBlock {
                instructions: head,
                terminator: Terminator {
                    kind: TerminatorKind::Branch {
                        condition: Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                    span: sp(),
                },
                span: sp(),
            },
            BasicBlock {
                instructions: body,
                terminator: Terminator {
                    kind: TerminatorKind::Return {
                        value: return_value,
                    },
                    span: sp(),
                },
                span: sp(),
            },
            BasicBlock {
                instructions: Vec::new(),
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: sp(),
                },
                span: sp(),
            },
        ],
        return_type,
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

fn found_branch_head(
    root_ty: Type,
    bindings: Vec<MirLocal>,
    _source: yom_mir::IterSourceKind,
    _mode: yom_mir::IterMode,
) -> Vec<MirLocal> {
    let mut locals = vec![local(root_ty, "root", true)];
    locals.extend(bindings);
    locals.push(local(Type::int(), "cursor", true));
    locals.push(local(Type::int(), "slot", true));
    locals.push(local(Type::bool(), "found", true));
    locals
}

#[test]
fn iteration_requires_initialized_array_and_dead_take_destination() {
    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(yom_types::Primitive::Int),
        length: 2,
    };
    let partial = function(
        "main",
        0,
        Vec::new(),
        vec![
            local(array_ty, "arr", true),
            borrowed(Type::int(), "x", false),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
        ],
        vec![
            instruction(InstructionKind::ArrayAlloc {
                dest: lid(0),
                element: yom_types::ArrayElement::Primitive(yom_types::Primitive::Int),
                length: 2,
            }),
            instruction(InstructionKind::IndexStore {
                object: lid(0),
                index: Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
                value: Operand::Const(yom_types::ConstValue::Int(1)),
            }),
            instruction(InstructionKind::Const {
                dest: lid(2),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(3),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(4),
                value: yom_types::ConstValue::Bool(false),
            }),
            instruction(InstructionKind::IterNext {
                dest: lid(1),
                root: lid(0),
                cursor: lid(2),
                slot: lid(3),
                found: lid(4),
                source: yom_mir::IterSourceKind::Array { length: 2 },
                mode: yom_mir::IterMode::Read,
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![partial]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::UNINITIALIZED_USE),
        "{diagnostics:?}"
    );

    let live_take = function(
        "main",
        0,
        Vec::new(),
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            local(Type::primitive(yom_types::Primitive::String), "x", true),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
        ],
        vec![
            instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: CallTarget::Collection {
                    op: yom_types::CollectionOp::New,
                    hash: None,
                    equals: None,
                    copy_a: false,
                    copy_b: false,
                },
                args: Vec::new(),
            }),
            instruction(InstructionKind::MakeString {
                dest: lid(1),
                value: "existing".to_owned(),
            }),
            instruction(InstructionKind::Const {
                dest: lid(2),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(3),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(4),
                value: yom_types::ConstValue::Bool(false),
            }),
            instruction(InstructionKind::IterNext {
                dest: lid(1),
                root: lid(0),
                cursor: lid(2),
                slot: lid(3),
                found: lid(4),
                source: yom_mir::IterSourceKind::List,
                mode: yom_mir::IterMode::Take,
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![live_take]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );
}

#[test]
fn iteration_found_false_edge_outputs_are_uninitialized_in_ownership() {
    let locals = found_branch_head(
        Type::Struct(SymbolId::from_index(0)),
        vec![local(
            Type::primitive(yom_types::Primitive::String),
            "x",
            true,
        )],
        yom_mir::IterSourceKind::List,
        yom_mir::IterMode::Take,
    );
    let head = vec![
        instruction(InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::Collection {
                op: yom_types::CollectionOp::New,
                hash: None,
                equals: None,
                copy_a: false,
                copy_b: false,
            },
            args: Vec::new(),
        }),
        instruction(InstructionKind::Const {
            dest: lid(2),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(3),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(4),
            value: yom_types::ConstValue::Bool(false),
        }),
        instruction(InstructionKind::IterNext {
            dest: lid(1),
            root: lid(0),
            cursor: lid(2),
            slot: lid(3),
            found: lid(4),
            source: yom_mir::IterSourceKind::List,
            mode: yom_mir::IterMode::Take,
        }),
    ];
    let false_drop = branch_function(locals, head.clone(), Vec::new(), Type::void(), None);
    // The false edge is block 2; put the use there by rebuilding with a
    // false block carrying a Drop.
    let mut false_drop = false_drop;
    false_drop.blocks[2].instructions = vec![instruction(InstructionKind::Drop { local: lid(1) })];
    let diagnostics = validate_module(&module(vec![false_drop]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );
}

#[test]
fn read_iteration_binding_rejects_ownership_mutations_and_mut_receiver() {
    let helper = function(
        "bump",
        1,
        vec![lid(0)],
        vec![param(Type::int(), "receiver", ParamMode::MutReceiver)],
        Vec::new(),
        Type::void(),
        None,
    );
    let read_locals = found_branch_head(
        Type::int(),
        vec![borrowed(Type::int(), "x", false)],
        yom_mir::IterSourceKind::List,
        yom_mir::IterMode::Read,
    );
    let head = vec![
        instruction(InstructionKind::Const {
            dest: lid(2),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(3),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(4),
            value: yom_types::ConstValue::Bool(false),
        }),
        instruction(InstructionKind::IterNext {
            dest: lid(1),
            root: lid(0),
            cursor: lid(2),
            slot: lid(3),
            found: lid(4),
            source: yom_mir::IterSourceKind::List,
            mode: yom_mir::IterMode::Read,
        }),
    ];

    let receiver_body = vec![instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(1)),
        args: vec![Operand::Local(lid(1))],
    })];
    let receiver_call = branch_function(
        read_locals.clone(),
        head.clone(),
        receiver_body,
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![receiver_call, helper]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let field_locals = found_branch_head(
        Type::Struct(SymbolId::from_index(0)),
        vec![borrowed(Type::Struct(SymbolId::from_index(1)), "x", false)],
        yom_mir::IterSourceKind::List,
        yom_mir::IterMode::Read,
    );
    let field_store = branch_function(
        field_locals,
        head.clone(),
        vec![instruction(InstructionKind::FieldStore {
            object: lid(1),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
            value: Operand::Const(yom_types::ConstValue::Int(7)),
        })],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![field_store]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let replace = branch_function(
        read_locals,
        head,
        vec![instruction(InstructionKind::Const {
            dest: lid(1),
            value: yom_types::ConstValue::Int(9),
        })],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![replace]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );
}

#[test]
fn borrowed_loop_bindings_cannot_return_copy_or_noncopy_values_in_ownership() {
    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(yom_types::Primitive::Int),
        length: 2,
    };
    for element_ty in [
        Type::Struct(SymbolId::from_index(1)),
        array_ty,
        Type::primitive(yom_types::Primitive::String),
    ] {
        for mode in [yom_mir::IterMode::Read, yom_mir::IterMode::Mut] {
            let diagnostics = validate_module(&module(vec![function(
                "main",
                0,
                Vec::new(),
                vec![
                    local(Type::Struct(SymbolId::from_index(0)), "root", true),
                    borrowed(element_ty, "x", mode == yom_mir::IterMode::Mut),
                    local(Type::int(), "cursor", true),
                    local(Type::int(), "slot", true),
                    local(Type::bool(), "found", true),
                ],
                vec![
                    instruction(InstructionKind::Call {
                        dest: Some(lid(0)),
                        target: CallTarget::Collection {
                            op: yom_types::CollectionOp::New,
                            hash: None,
                            equals: None,
                            copy_a: false,
                            copy_b: false,
                        },
                        args: Vec::new(),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(2),
                        value: yom_types::ConstValue::Int(0),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(3),
                        value: yom_types::ConstValue::Int(0),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(4),
                        value: yom_types::ConstValue::Bool(false),
                    }),
                    instruction(InstructionKind::IterNext {
                        dest: lid(1),
                        root: lid(0),
                        cursor: lid(2),
                        slot: lid(3),
                        found: lid(4),
                        source: yom_mir::IterSourceKind::List,
                        mode,
                    }),
                ],
                element_ty,
                Some(Operand::Local(lid(1))),
            )]));
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
                "{element_ty:?} {mode:?}: {diagnostics:?}"
            );
        }
    }
}

#[test]
fn read_iteration_derived_views_and_buffer_push_are_immutable_in_ownership() {
    let buffer_ty = Type::primitive(yom_types::Primitive::Buffer);
    let direct = function(
        "main",
        0,
        Vec::new(),
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(buffer_ty, "x", false),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
        ],
        vec![
            instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: CallTarget::Collection {
                    op: yom_types::CollectionOp::New,
                    hash: None,
                    equals: None,
                    copy_a: false,
                    copy_b: false,
                },
                args: Vec::new(),
            }),
            instruction(InstructionKind::Const {
                dest: lid(2),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(3),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(4),
                value: yom_types::ConstValue::Bool(false),
            }),
            instruction(InstructionKind::IterNext {
                dest: lid(1),
                root: lid(0),
                cursor: lid(2),
                slot: lid(3),
                found: lid(4),
                source: yom_mir::IterSourceKind::List,
                mode: yom_mir::IterMode::Read,
            }),
            instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::BufferPush,
                args: vec![
                    Operand::Local(lid(1)),
                    Operand::Const(yom_types::ConstValue::Uint(1)),
                ],
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![direct]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let holder_ty = Type::Struct(SymbolId::from_index(1));
    let helper = function(
        "bump",
        1,
        vec![lid(0)],
        vec![param(holder_ty, "receiver", ParamMode::MutReceiver)],
        Vec::new(),
        Type::void(),
        None,
    );
    let derived_locals = || {
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(holder_ty, "x", false),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
            borrowed(holder_ty, "field", false),
        ]
    };
    let prefix = vec![
        instruction(InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::Collection {
                op: yom_types::CollectionOp::New,
                hash: None,
                equals: None,
                copy_a: false,
                copy_b: false,
            },
            args: Vec::new(),
        }),
        instruction(InstructionKind::Const {
            dest: lid(2),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(3),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(4),
            value: yom_types::ConstValue::Bool(false),
        }),
        instruction(InstructionKind::IterNext {
            dest: lid(1),
            root: lid(0),
            cursor: lid(2),
            slot: lid(3),
            found: lid(4),
            source: yom_mir::IterSourceKind::List,
            mode: yom_mir::IterMode::Read,
        }),
        instruction(InstructionKind::FieldLoad {
            dest: lid(5),
            object: Operand::Local(lid(1)),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
        }),
    ];

    let mut receiver_instructions = prefix.clone();
    receiver_instructions.push(instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(1)),
        args: vec![Operand::Local(lid(5))],
    }));
    let receiver_call = function(
        "main",
        0,
        Vec::new(),
        derived_locals(),
        receiver_instructions,
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![receiver_call, helper]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let mut field_instructions = prefix;
    field_instructions.push(instruction(InstructionKind::FieldStore {
        object: lid(5),
        struct_symbol: SymbolId::from_index(1),
        field_index: 0,
        value: Operand::Const(yom_types::ConstValue::Int(7)),
    }));
    let field_store = function(
        "main",
        0,
        Vec::new(),
        derived_locals(),
        field_instructions,
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![field_store]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let derived_buffer_locals = || {
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(holder_ty, "x", false),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
            borrowed(buffer_ty, "field", false),
        ]
    };
    let mut buffer_instructions = vec![
        instruction(InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::Collection {
                op: yom_types::CollectionOp::New,
                hash: None,
                equals: None,
                copy_a: false,
                copy_b: false,
            },
            args: Vec::new(),
        }),
        instruction(InstructionKind::Const {
            dest: lid(2),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(3),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(4),
            value: yom_types::ConstValue::Bool(false),
        }),
        instruction(InstructionKind::IterNext {
            dest: lid(1),
            root: lid(0),
            cursor: lid(2),
            slot: lid(3),
            found: lid(4),
            source: yom_mir::IterSourceKind::List,
            mode: yom_mir::IterMode::Read,
        }),
        instruction(InstructionKind::FieldLoad {
            dest: lid(5),
            object: Operand::Local(lid(1)),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
        }),
    ];
    buffer_instructions.push(instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::BufferPush,
        args: vec![
            Operand::Local(lid(5)),
            Operand::Const(yom_types::ConstValue::Uint(1)),
        ],
    }));
    let derived_buffer = function(
        "main",
        0,
        Vec::new(),
        derived_buffer_locals(),
        buffer_instructions,
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![derived_buffer]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );
}

fn moved_read_view_ownership_function(
    action: impl FnOnce(usize) -> Vec<Instruction>,
) -> MirFunction {
    let holder_ty = Type::Struct(SymbolId::from_index(1));
    let mut instructions = vec![
        instruction(InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::Collection {
                op: yom_types::CollectionOp::New,
                hash: None,
                equals: None,
                copy_a: false,
                copy_b: false,
            },
            args: Vec::new(),
        }),
        instruction(InstructionKind::Const {
            dest: lid(2),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(3),
            value: yom_types::ConstValue::Int(0),
        }),
        instruction(InstructionKind::Const {
            dest: lid(4),
            value: yom_types::ConstValue::Bool(false),
        }),
        instruction(InstructionKind::IterNext {
            dest: lid(1),
            root: lid(0),
            cursor: lid(2),
            slot: lid(3),
            found: lid(4),
            source: yom_mir::IterSourceKind::List,
            mode: yom_mir::IterMode::Read,
        }),
        instruction(InstructionKind::FieldLoad {
            dest: lid(5),
            object: Operand::Local(lid(1)),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
        }),
        instruction(InstructionKind::Move {
            dest: lid(6),
            source: lid(5),
        }),
    ];
    instructions.extend(action(6));
    function(
        "main",
        0,
        Vec::new(),
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(holder_ty, "x", false),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
            local(holder_ty, "view", true),
            local(holder_ty, "alias", true),
        ],
        instructions,
        Type::void(),
        None,
    )
}

#[test]
fn read_view_move_laundering_is_rejected_in_ownership() {
    let direct = moved_read_view_ownership_function(|_| Vec::new());
    let diagnostics = validate_module(&module(vec![direct]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
        "{diagnostics:?}"
    );

    let field_store = moved_read_view_ownership_function(|alias| {
        vec![instruction(InstructionKind::FieldStore {
            object: lid(alias),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
            value: Operand::Const(yom_types::ConstValue::Int(7)),
        })]
    });
    let diagnostics = validate_module(&module(vec![field_store]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let helper = function(
        "bump",
        1,
        vec![lid(0)],
        vec![param(
            Type::Struct(SymbolId::from_index(1)),
            "receiver",
            ParamMode::MutReceiver,
        )],
        Vec::new(),
        Type::void(),
        None,
    );
    let receiver_call = moved_read_view_ownership_function(|alias| {
        vec![instruction(InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(SymbolId::from_index(1)),
            args: vec![Operand::Local(lid(alias))],
        })]
    });
    let diagnostics = validate_module(&module(vec![receiver_call, helper]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    let buffer_push = moved_read_view_ownership_function(|alias| {
        vec![instruction(InstructionKind::Call {
            dest: None,
            target: CallTarget::BufferPush,
            args: vec![
                Operand::Local(lid(alias)),
                Operand::Const(yom_types::ConstValue::Uint(1)),
            ],
        })]
    });
    let diagnostics = validate_module(&module(vec![buffer_push]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    // IndexLoad with forged non-borrowed metadata, Move, then FieldStore.
    let holder_ty = Type::Struct(SymbolId::from_index(1));
    let index_move = function(
        "main",
        0,
        Vec::new(),
        vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(
                Type::Array {
                    element: yom_types::ArrayElement::Struct(SymbolId::from_index(1)),
                    length: 2,
                },
                "x",
                false,
            ),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
            local(holder_ty, "view", true),
            local(holder_ty, "alias", true),
        ],
        vec![
            instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: CallTarget::Collection {
                    op: yom_types::CollectionOp::New,
                    hash: None,
                    equals: None,
                    copy_a: false,
                    copy_b: false,
                },
                args: Vec::new(),
            }),
            instruction(InstructionKind::Const {
                dest: lid(2),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(3),
                value: yom_types::ConstValue::Int(0),
            }),
            instruction(InstructionKind::Const {
                dest: lid(4),
                value: yom_types::ConstValue::Bool(false),
            }),
            instruction(InstructionKind::IterNext {
                dest: lid(1),
                root: lid(0),
                cursor: lid(2),
                slot: lid(3),
                found: lid(4),
                source: yom_mir::IterSourceKind::List,
                mode: yom_mir::IterMode::Read,
            }),
            instruction(InstructionKind::IndexLoad {
                dest: lid(5),
                object: Operand::Local(lid(1)),
                index: Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
            }),
            instruction(InstructionKind::Move {
                dest: lid(6),
                source: lid(5),
            }),
            instruction(InstructionKind::FieldStore {
                object: lid(6),
                struct_symbol: SymbolId::from_index(1),
                field_index: 0,
                value: Operand::Const(yom_types::ConstValue::Int(7)),
            }),
        ],
        Type::void(),
        None,
    );
    let diagnostics = validate_module(&module(vec![index_move]));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT),
        "{diagnostics:?}"
    );

    // Mut-derived FieldLoad + Move + mutation remains accepted.
    let mut_derived = MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals: vec![
            local(Type::Struct(SymbolId::from_index(0)), "root", true),
            borrowed(holder_ty, "x", true),
            local(Type::int(), "cursor", true),
            local(Type::int(), "slot", true),
            local(Type::bool(), "found", true),
            local(holder_ty, "view", true),
            local(holder_ty, "alias", true),
        ],
        blocks: vec![
            BasicBlock {
                instructions: vec![
                    instruction(InstructionKind::Call {
                        dest: Some(lid(0)),
                        target: CallTarget::Collection {
                            op: yom_types::CollectionOp::New,
                            hash: None,
                            equals: None,
                            copy_a: false,
                            copy_b: false,
                        },
                        args: Vec::new(),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(2),
                        value: yom_types::ConstValue::Int(0),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(3),
                        value: yom_types::ConstValue::Int(0),
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(4),
                        value: yom_types::ConstValue::Bool(false),
                    }),
                    instruction(InstructionKind::IterNext {
                        dest: lid(1),
                        root: lid(0),
                        cursor: lid(2),
                        slot: lid(3),
                        found: lid(4),
                        source: yom_mir::IterSourceKind::List,
                        mode: yom_mir::IterMode::Mut,
                    }),
                ],
                terminator: Terminator {
                    kind: TerminatorKind::Branch {
                        condition: Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                    span: sp(),
                },
                span: sp(),
            },
            BasicBlock {
                instructions: vec![
                    instruction(InstructionKind::FieldLoad {
                        dest: lid(5),
                        object: Operand::Local(lid(1)),
                        struct_symbol: SymbolId::from_index(1),
                        field_index: 0,
                    }),
                    instruction(InstructionKind::Move {
                        dest: lid(6),
                        source: lid(5),
                    }),
                    instruction(InstructionKind::FieldStore {
                        object: lid(6),
                        struct_symbol: SymbolId::from_index(1),
                        field_index: 0,
                        value: Operand::Const(yom_types::ConstValue::Int(7)),
                    }),
                ],
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: sp(),
                },
                span: sp(),
            },
            BasicBlock {
                instructions: Vec::new(),
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: sp(),
                },
                span: sp(),
            },
        ],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let diagnostics = validate_module(&module(vec![mut_derived]));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}
