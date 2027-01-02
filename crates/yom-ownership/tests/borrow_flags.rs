//! P3.03 ownership-mirror regression: an exclusive (`mut` /
//! `mut self`) call argument may be replaced by the callee, so a
//! known bool value recorded for that slot (here a forged
//! `$flag_0` drop-flag local) must not prune a reachable CFG edge
//! in the ownership flow. Hand-built MIR is only validated, never
//! executed.

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, CallTarget, ConstValue, Instruction, InstructionKind, LocalId, MirEnum,
    MirEnumField, MirField, MirFunction, MirLocal, MirModule, MirStruct, MirVariant, Operand,
    ParamMode, Terminator, TerminatorKind,
};
use yom_ownership::{validate_module, validate_result_handling};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Layout, Primitive, Type};

const BOX_SYM: usize = 0;
const SET_FALSE_SYM: usize = 107;
const SET_FALSE_RECEIVER_SYM: usize = 108;
const MAIN_SYM: usize = 200;

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn bid(index: usize) -> BlockId {
    BlockId::from_index(index)
}

fn string_ty() -> Type {
    Type::primitive(Primitive::String)
}

fn bool_ty() -> Type {
    Type::bool()
}

fn box_ty() -> Type {
    Type::Struct(SymbolId::from_index(BOX_SYM))
}

fn box_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(BOX_SYM),
        name: "Box".to_owned(),
        fields: vec![
            MirField {
                name: "text".to_owned(),
                ty: string_ty(),
                offset: 0,
            },
            MirField {
                name: "n".to_owned(),
                ty: Type::int(),
                offset: 8,
            },
        ],
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn loc(ty: Type, name: &str) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: true,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn bloc(ty: Type, name: &str) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: false,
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

fn instr(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn block(instructions: Vec<Instruction>, kind: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator { kind, span: sp() },
        span: sp(),
    }
}

fn ret_none() -> TerminatorKind {
    TerminatorKind::Return { value: None }
}

fn goto(target: usize) -> TerminatorKind {
    TerminatorKind::Goto {
        target: bid(target),
    }
}

fn branch(condition: LocalId, then_block: usize, else_block: usize) -> TerminatorKind {
    TerminatorKind::Branch {
        condition: Operand::Local(condition),
        then_block: bid(then_block),
        else_block: bid(else_block),
    }
}

fn func(
    name: &str,
    symbol: usize,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(symbol)),
        name: name.to_owned(),
        params,
        locals,
        blocks,
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

fn field_load(dest: usize, object: LocalId, field_index: usize) -> Instruction {
    instr(InstructionKind::FieldLoad {
        dest: lid(dest),
        object: Operand::Local(object),
        struct_symbol: SymbolId::from_index(BOX_SYM),
        field_index,
    })
}

fn make_string(dest: usize) -> Instruction {
    instr(InstructionKind::MakeString {
        dest: lid(dest),
        value: "hi".to_owned(),
    })
}

fn print_instr(local: LocalId) -> Instruction {
    instr(InstructionKind::Call {
        dest: None,
        target: CallTarget::Print,
        args: vec![Operand::Local(local)],
    })
}

fn module_with(main: MirFunction, extra: Vec<MirFunction>) -> MirModule {
    let mut functions = extra;
    functions.push(main);
    MirModule {
        enums: Vec::new(),
        structs: vec![box_struct()],
        functions,
        tests: Vec::new(),
    }
}

fn exclusive_flag_module(callee: MirFunction, drop_owner: bool) -> MirModule {
    // Mirrors the verifier repro: %2 is a forged drop-flag local
    // for %0 passed as an exclusive call argument, so its known
    // `true` value must not prune the drop edge bb3.
    //   bb0: StructAlloc %0; MakeString %3; Store %0.text = %3;
    //        FieldLoad %1 = %0.text; Const %2 = true; Goto bb1
    //   bb1: BorrowMut(0,%2); Call set_false([%2]); EndBorrow(0,%2);
    //        Branch %2 -> bb2 / bb3
    //   bb2: Goto bb4
    //   bb3: [Drop %0]; Goto bb4
    //   bb4: FieldLoad %4 = %0.text; Print(%4)
    let drop_instructions = if drop_owner {
        vec![instr(InstructionKind::Drop { local: lid(0) })]
    } else {
        Vec::new()
    };
    let symbol = callee.symbol.expect("callee symbol").index();
    module_with(
        func(
            "main",
            MAIN_SYM,
            Vec::new(),
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(bool_ty(), "$flag_0"),
                loc(string_ty(), "tmp"),
                bloc(string_ty(), "view2"),
            ],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        make_string(3),
                        instr(InstructionKind::FieldStore {
                            object: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                            field_index: 0,
                            value: Operand::Local(lid(3)),
                        }),
                        field_load(1, lid(0), 0),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(true),
                        }),
                    ],
                    goto(1),
                ),
                block(
                    vec![
                        instr(InstructionKind::BorrowMut {
                            arg_index: 0,
                            local: lid(2),
                        }),
                        instr(InstructionKind::Call {
                            dest: None,
                            target: CallTarget::Function(SymbolId::from_index(symbol)),
                            args: vec![Operand::Local(lid(2))],
                        }),
                        instr(InstructionKind::EndBorrow {
                            arg_index: 0,
                            local: lid(2),
                        }),
                    ],
                    branch(lid(2), 2, 3),
                ),
                block(Vec::new(), goto(4)),
                block(drop_instructions, goto(4)),
                block(
                    vec![field_load(4, lid(0), 0), print_instr(lid(4))],
                    ret_none(),
                ),
            ],
        ),
        vec![callee],
    )
}

#[test]
fn exclusive_call_cannot_prune_the_owner_drop_edge_through_a_forged_flag() {
    // `set_false(mut b: bool)` writes its parameter false; a bool
    // `mut self` receiver may not write its own slot, so its body
    // is empty — ownership must still treat both exclusive modes
    // as replacing the argument slot's known bool value.
    let callees = [
        func(
            "set_false",
            SET_FALSE_SYM,
            vec![lid(0)],
            vec![param(bool_ty(), "b", ParamMode::Mut)],
            vec![block(
                vec![instr(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Bool(false),
                })],
                ret_none(),
            )],
        ),
        func(
            "Flag.set_false",
            SET_FALSE_RECEIVER_SYM,
            vec![lid(0)],
            vec![param(bool_ty(), "self", ParamMode::MutReceiver)],
            vec![block(Vec::new(), ret_none())],
        ),
    ];
    for callee in callees {
        // With the drop edge reachable, the join sees the owner
        // as moved on one path and the fresh reload is rejected.
        let diagnostics = validate_module(&exclusive_flag_module(callee.clone(), true));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("box")
            }),
            "expected use-after-move for `box` at the join, got {diagnostics:?}"
        );
        // Positive control: without the drop, the same reload
        // after the exclusive call is clean on both edges.
        let clean = validate_module(&exclusive_flag_module(callee, false));
        assert!(clean.is_empty(), "expected no diagnostics, got {clean:?}");
    }
}

fn guarded_drop_module(flag_name: &str) -> MirModule {
    // 0 s, 1 tmp, 2 flag: move %0 into %1, retire the flag to
    // false, and guard a (now duplicate) Drop %0 behind it.
    module_with(
        func(
            "main",
            MAIN_SYM,
            Vec::new(),
            vec![
                loc(string_ty(), "s"),
                loc(string_ty(), "tmp"),
                loc(bool_ty(), flag_name),
            ],
            vec![
                block(
                    vec![
                        make_string(0),
                        instr(InstructionKind::Move {
                            dest: lid(1),
                            source: lid(0),
                        }),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(false),
                        }),
                    ],
                    branch(lid(2), 1, 2),
                ),
                block(
                    vec![
                        instr(InstructionKind::Drop { local: lid(0) }),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(false),
                        }),
                    ],
                    goto(2),
                ),
                block(Vec::new(), ret_none()),
            ],
        ),
        Vec::new(),
    )
}

#[test]
fn valid_guard_pruning_still_skips_the_retired_drop() {
    // A real `$flag_0` with a statically known false value still
    // prunes the guarded drop, exactly as valid lowering emits.
    let clean = validate_module(&guarded_drop_module("$flag_0"));
    assert!(clean.is_empty(), "expected no diagnostics, got {clean:?}");
}

#[test]
fn foreign_call_reads_its_string_argument_and_allows_reuse() {
    // ADR-034: a foreign call reads its single string argument for
    // the call only, so the borrowed local stays live afterwards;
    // its Result destination is discharged by `discard_result`.
    let result_symbol = SymbolId::from_index(77);
    let mut module = module_with(
        func(
            "main",
            MAIN_SYM,
            Vec::new(),
            vec![
                loc(string_ty(), "input"),
                loc(Type::Enum(result_symbol), "result"),
            ],
            vec![block(
                vec![
                    make_string(0),
                    instr(InstructionKind::Borrow {
                        arg_index: 0,
                        local: lid(0),
                    }),
                    instr(InstructionKind::Call {
                        dest: Some(lid(1)),
                        target: CallTarget::Foreign(yom_mir::OperationId([1; 32])),
                        args: vec![Operand::Local(lid(0))],
                    }),
                    instr(InstructionKind::EndBorrow {
                        arg_index: 0,
                        local: lid(0),
                    }),
                    instr(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::DiscardResult,
                        args: vec![Operand::Local(lid(1))],
                    }),
                    print_instr(lid(0)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    module.enums.push(MirEnum {
        symbol: result_symbol,
        name: "Result[int, int]".to_owned(),
        variants: vec![
            MirVariant {
                name: "Ok".to_owned(),
                discriminant: 0,
                payload: vec![MirEnumField {
                    ty: Type::int(),
                    offset: 8,
                }],
            },
            MirVariant {
                name: "Err".to_owned(),
                discriminant: 1,
                payload: vec![MirEnumField {
                    ty: Type::int(),
                    offset: 8,
                }],
            },
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    });

    let ownership = validate_module(&module);
    assert!(
        ownership.is_empty(),
        "expected no ownership diagnostics, got {ownership:?}"
    );
    let handling = validate_result_handling(&module);
    assert!(
        handling.is_empty(),
        "expected no result-handling diagnostics, got {handling:?}"
    );
}

#[test]
fn forged_flag_name_without_a_valid_target_does_not_prune() {
    // `$flag_99` names no local in this function, so it is not an
    // actual flag local: both edges stay reachable and the
    // duplicate drop on the guarded edge is reported.
    let diagnostics = validate_module(&guarded_drop_module("$flag_99"));
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                && diagnostic.message.contains("drop of moved")
        }),
        "expected duplicate-drop diagnostic, got {diagnostics:?}"
    );
}
