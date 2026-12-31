//! P3.07/F1 ownership-mirror regressions: a possibly-incomplete
//! enum payload (a `Text(string)` with no store) joined with a
//! complete value of another variant — or with an untracked call
//! result — stays possibly incomplete in the ownership aggregate
//! join, so dispatch/unpack of the joined value is rejected with
//! `E2015`. Joining two complete different variants stays accepted.
//! Hand-built MIR is only validated, never executed.

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, ConstValue, EnumEdge, Instruction, InstructionKind, LocalId, MirEnum,
    MirEnumField, MirFunction, MirLocal, MirModule, MirVariant, Operand, ParamMode, Terminator,
    TerminatorKind,
};
use yom_ownership::validate_module;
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
fn instr(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}
fn loc(ty: Type) -> MirLocal {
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
fn block(instructions: Vec<Instruction>, kind: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator { kind, span: sp() },
        span: sp(),
    }
}
fn goto(target: usize) -> TerminatorKind {
    TerminatorKind::Goto {
        target: bid(target),
    }
}
fn branch_const(then_block: usize, else_block: usize) -> TerminatorKind {
    TerminatorKind::Branch {
        condition: Operand::Const(ConstValue::Bool(true)),
        then_block: bid(then_block),
        else_block: bid(else_block),
    }
}
fn dispatch(object: LocalId) -> TerminatorKind {
    TerminatorKind::EnumDispatch {
        object: Operand::Local(object),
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
    }
}
fn unpack(object: usize, variant_index: usize, dests: &[usize]) -> Instruction {
    instr(InstructionKind::EnumUnpack {
        object: lid(object),
        enum_symbol: sym(2),
        variant_index,
        dests: dests.iter().map(|d| lid(*d)).collect(),
    })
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
fn label_enum() -> MirEnum {
    MirEnum {
        symbol: sym(2),
        name: "Label".to_owned(),
        variants: vec![
            MirVariant {
                name: "Text".to_owned(),
                discriminant: 5,
                payload: vec![MirEnumField {
                    ty: Type::primitive(Primitive::String),
                    offset: 8,
                }],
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
fn module(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        structs: Vec::new(),
        enums: vec![label_enum()],
        functions,
        tests: Vec::new(),
    }
}
fn label_ty() -> Type {
    Type::Enum(sym(2))
}
fn alloc(dest: usize, variant_index: usize) -> Instruction {
    instr(InstructionKind::EnumAlloc {
        dest: lid(dest),
        enum_symbol: sym(2),
        variant_index,
    })
}
fn store_text(dest: usize, temp: usize) -> Vec<Instruction> {
    vec![
        alloc(dest, 0),
        instr(InstructionKind::MakeString {
            dest: lid(temp),
            value: "hi".to_owned(),
        }),
        instr(InstructionKind::EnumFieldStore {
            object: lid(dest),
            enum_symbol: sym(2),
            variant_index: 0,
            field_index: 0,
            value: Operand::Local(lid(temp)),
        }),
    ]
}
fn dispatch_tail(object: usize) -> Vec<BasicBlock> {
    vec![
        block(vec![], dispatch(lid(object))),
        block(vec![unpack(object, 0, &[1])], goto(6)),
        block(vec![unpack(object, 1, &[])], goto(6)),
        block(vec![], TerminatorKind::Return { value: None }),
    ]
}
fn assert_partially_initialized(functions: Vec<MirFunction>, label: &str) {
    let diagnostics = validate_module(&module(functions));
    assert!(
        diagnostics.iter().any(|d| {
            d.code == DiagnosticCode::UNINITIALIZED_USE
                && d.message.contains("partially initialized")
        }),
        "{label}: expected a partially-initialized E2015, got {diagnostics:?}"
    );
}

#[test]
fn partial_text_joined_with_complete_blank_is_rejected() {
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(vec![alloc(0, 0)], goto(3)),
        block(vec![alloc(0, 1)], goto(3)),
    ];
    blocks.extend(dispatch_tail(0));
    let function = func(
        "main",
        50,
        Vec::new(),
        vec![
            loc(label_ty()),
            loc(Type::primitive(Primitive::String)),
            loc(Type::primitive(Primitive::String)),
        ],
        blocks,
        Type::void(),
    );
    assert_partially_initialized(vec![function], "partial-vs-blank");
}

#[test]
fn tracked_partial_joined_with_untracked_call_result_is_rejected() {
    let callee = func(
        "make_blank",
        51,
        Vec::new(),
        vec![loc(label_ty())],
        vec![block(
            vec![alloc(0, 1)],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        label_ty(),
    );
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(vec![alloc(0, 0)], goto(3)),
        block(
            vec![instr(InstructionKind::Call {
                dest: Some(lid(0)),
                target: yom_mir::CallTarget::Function(sym(51)),
                args: vec![],
            })],
            goto(3),
        ),
    ];
    blocks.extend(dispatch_tail(0));
    let function = func(
        "main",
        50,
        Vec::new(),
        vec![
            loc(label_ty()),
            loc(Type::primitive(Primitive::String)),
            loc(Type::primitive(Primitive::String)),
        ],
        blocks,
        Type::void(),
    );
    assert_partially_initialized(vec![function, callee], "partial-vs-untracked");
}

#[test]
fn complete_different_variant_join_is_accepted() {
    let mut blocks = vec![
        block(vec![], branch_const(1, 2)),
        block(store_text(0, 2), goto(3)),
        block(vec![alloc(0, 1)], goto(3)),
    ];
    blocks.extend(dispatch_tail(0));
    let function = func(
        "main",
        50,
        Vec::new(),
        vec![
            loc(label_ty()),
            loc(Type::primitive(Primitive::String)),
            loc(Type::primitive(Primitive::String)),
        ],
        blocks,
        Type::void(),
    );
    let diagnostics = validate_module(&module(vec![function]));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}
