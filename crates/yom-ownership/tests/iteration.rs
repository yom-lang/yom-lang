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
