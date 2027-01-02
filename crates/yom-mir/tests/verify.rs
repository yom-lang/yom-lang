//! MIR verifier tests: valid CFG acceptance and malformed-MIR rejection.

mod common;

use common::{fixture, lower_source};
use yom_diagnostics::DiagnosticCode;
use yom_hir::UnaryOp;
use yom_mir::{
    BasicBlock, BinaryOp, BlockId, CallTarget, ConstValue, Instruction, InstructionKind, LocalId,
    MirField, MirFunction, MirLocal, MirModule, MirStruct, Operand, ParamMode, Terminator,
    TerminatorKind, TrapKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn bid(index: usize) -> BlockId {
    BlockId::from_index(index)
}

fn local(ty: Type, is_param: bool) -> MirLocal {
    MirLocal {
        ty,
        name: "local".to_owned(),
        span: Some(sp()),
        mutable: !is_param,
        is_param,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn local_flags(ty: Type, name: &str, is_param: bool, is_borrowed: bool) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: !is_param && !is_borrowed,
        is_param,
        is_borrowed,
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

fn string_local() -> MirLocal {
    local(Type::primitive(Primitive::String), false)
}

fn make_string(dest: usize) -> Instruction {
    instruction(InstructionKind::MakeString {
        dest: lid(dest),
        value: "hi".to_owned(),
    })
}

fn main_function(
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
) -> MirFunction {
    function(
        "main",
        Some(SymbolId::from_index(0)),
        params,
        locals,
        blocks,
        Type::void(),
    )
}

fn void_fn_with(params: Vec<LocalId>, locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirModule {
    module_of(vec![function(
        "main",
        Some(SymbolId::from_index(0)),
        params,
        locals,
        blocks,
        Type::void(),
    )])
}

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn borrow(arg_index: usize, local: usize) -> Instruction {
    instruction(InstructionKind::Borrow {
        arg_index,
        local: lid(local),
    })
}

fn borrow_mut(arg_index: usize, local: usize) -> Instruction {
    instruction(InstructionKind::BorrowMut {
        arg_index,
        local: lid(local),
    })
}

fn end_borrow(arg_index: usize, local: usize) -> Instruction {
    instruction(InstructionKind::EndBorrow {
        arg_index,
        local: lid(local),
    })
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

fn function(
    name: &str,
    symbol: Option<SymbolId>,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
    return_type: Type,
) -> MirFunction {
    MirFunction {
        symbol,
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

fn simple_function(
    name: &str,
    symbol: usize,
    params: Vec<MirLocal>,
    return_type: Type,
) -> MirFunction {
    let param_ids = (0..params.len()).map(lid).collect();
    function(
        name,
        Some(SymbolId::from_index(symbol)),
        param_ids,
        params,
        vec![block(Vec::new(), ret_none())],
        return_type,
    )
}

fn module_of(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        enums: Vec::new(),
        structs: Vec::new(),
        functions,
        tests: Vec::new(),
    }
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(!diagnostics.is_empty());
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
        assert!(diagnostic.message.contains("invalid MIR"));
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected a diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn all_lowered_valid_fixtures_verify() {
    for name in [
        "valid/arith_control.yom",
        "valid/factorial.yom",
        "valid/hello.yom",
        "valid/print_builtins.yom",
        "valid/tests.yom",
    ] {
        let module = lower_source(&fixture(name));
        let verified = verify_module(&module).unwrap_or_else(|errors| {
            panic!("{name} failed verification: {errors:?}");
        });
        assert_eq!(verified.module().functions.len(), module.functions.len());
    }
}

#[test]
fn minimal_valid_functions_and_traps_verify() {
    let void_main = simple_function("main", 0, Vec::new(), Type::void());
    assert!(verify_module(&module_of(vec![void_main])).is_ok());

    let trap_only = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            Vec::new(),
            TerminatorKind::Trap {
                kind: TrapKind::Overflow,
            },
        )],
        Type::void(),
    );
    assert!(verify_module(&module_of(vec![trap_only])).is_ok());
}

#[test]
fn branch_and_goto_targets_are_validated() {
    let bad_goto = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(Vec::new(), goto(4))],
        Type::void(),
    );
    expect_invalid(&module_of(vec![bad_goto]), "not a defined block");

    let bad_branch = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            Vec::new(),
            TerminatorKind::Branch {
                condition: Operand::Const(ConstValue::Bool(true)),
                then_block: bid(7),
                else_block: bid(8),
            },
        )],
        Type::void(),
    );
    expect_invalid(&module_of(vec![bad_branch]), "not a defined block");
}

#[test]
fn operand_types_and_local_indices_are_checked() {
    let undefined = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![block(
            vec![instruction(InstructionKind::Copy {
                dest: lid(0),
                source: Operand::Local(lid(5)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::int(),
    );
    expect_invalid(&module_of(vec![undefined]), "undefined local %5");

    let type_mismatch = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![
            local(Type::primitive(Primitive::I32), false),
            local(Type::int(), false),
        ],
        vec![block(
            vec![
                instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(7),
                }),
                instruction(InstructionKind::Copy {
                    dest: lid(0),
                    source: Operand::Local(lid(1)),
                }),
            ],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::primitive(Primitive::I32),
    );
    expect_invalid(&module_of(vec![type_mismatch]), "type mismatch");

    let bad_condition = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Int(1),
                })],
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(0)),
                    then_block: bid(1),
                    else_block: bid(1),
                },
            ),
            block(Vec::new(), ret_none()),
        ],
        Type::void(),
    );
    expect_invalid(&module_of(vec![bad_condition]), "branch condition");
}

#[test]
fn constants_must_match_destination_ranges_and_kinds() {
    let out_of_range = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::primitive(Primitive::U8), false)],
        vec![block(
            vec![instruction(InstructionKind::Const {
                dest: lid(0),
                value: ConstValue::Uint(256),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::primitive(Primitive::U8),
    );
    expect_invalid(
        &module_of(vec![out_of_range]),
        "does not match destination type",
    );

    let wrong_kind = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::bool(), false)],
        vec![block(
            vec![instruction(InstructionKind::Const {
                dest: lid(0),
                value: ConstValue::Bool(true),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Const(ConstValue::String("x".to_owned()))),
            },
        )],
        Type::bool(),
    );
    expect_invalid(&module_of(vec![wrong_kind]), "does not match expected type");
}

#[test]
fn unary_and_binary_instructions_are_type_checked() {
    let bad_not = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![block(
            vec![instruction(InstructionKind::Unary {
                dest: lid(0),
                op: UnaryOp::Not,
                operand: Operand::Const(ConstValue::Int(1)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::int(),
    );
    expect_invalid(&module_of(vec![bad_not]), "requires bool destination");

    let negate_unsigned = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::primitive(Primitive::U8), false)],
        vec![block(
            vec![instruction(InstructionKind::Unary {
                dest: lid(0),
                op: UnaryOp::Neg,
                operand: Operand::Const(ConstValue::Uint(1)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::primitive(Primitive::U8),
    );
    expect_invalid(&module_of(vec![negate_unsigned]), "unary `-` is not valid");

    let dest_mismatch = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::primitive(Primitive::I32), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Add,
                operand_ty: Type::int(),
                lhs: Operand::Const(ConstValue::Int(1)),
                rhs: Operand::Const(ConstValue::Int(2)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::primitive(Primitive::I32),
    );
    expect_invalid(
        &module_of(vec![dest_mismatch]),
        "does not match operand type",
    );

    let bool_add = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::bool(), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Add,
                operand_ty: Type::bool(),
                lhs: Operand::Const(ConstValue::Bool(true)),
                rhs: Operand::Const(ConstValue::Bool(false)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::bool(),
    );
    expect_invalid(&module_of(vec![bool_add]), "requires numeric operands");

    let float_rem = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::primitive(Primitive::F64), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Rem,
                operand_ty: Type::primitive(Primitive::F64),
                lhs: Operand::Const(ConstValue::Float64(1.0)),
                rhs: Operand::Const(ConstValue::Float64(2.0)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::primitive(Primitive::F64),
    );
    expect_invalid(&module_of(vec![float_rem]), "requires integer operands");

    let comparison_not_bool = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Eq,
                operand_ty: Type::int(),
                lhs: Operand::Const(ConstValue::Int(1)),
                rhs: Operand::Const(ConstValue::Int(1)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::int(),
    );
    expect_invalid(
        &module_of(vec![comparison_not_bool]),
        "comparison destination must be bool",
    );

    let void_equality = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::bool(), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Eq,
                operand_ty: Type::void(),
                lhs: Operand::Const(ConstValue::Bool(true)),
                rhs: Operand::Const(ConstValue::Bool(true)),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::bool(),
    );
    expect_invalid(
        &module_of(vec![void_equality]),
        "not valid for operand type `void`",
    );

    let string_ordering = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::bool(), false), string_local(), string_local()],
        vec![block(
            vec![
                make_string(1),
                make_string(2),
                instruction(InstructionKind::Binary {
                    dest: lid(0),
                    op: BinaryOp::Lt,
                    operand_ty: Type::primitive(Primitive::String),
                    lhs: Operand::Local(lid(1)),
                    rhs: Operand::Local(lid(2)),
                }),
            ],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::bool(),
    );
    assert!(verify_module(&module_of(vec![string_ordering])).is_ok());
}

fn call_module(main_locals: Vec<MirLocal>, call: InstructionKind, return_type: Type) -> MirModule {
    let callee = simple_function(
        "callee",
        0,
        vec![local(Type::primitive(Primitive::I32), true)],
        Type::primitive(Primitive::I32),
    );
    let main = function(
        "main",
        Some(SymbolId::from_index(1)),
        Vec::new(),
        main_locals,
        vec![block(
            vec![instruction(call)],
            TerminatorKind::Return { value: None },
        )],
        return_type,
    );
    module_of(vec![callee, main])
}

#[test]
fn call_targets_arity_return_types_and_destinations_are_checked() {
    let wrong_arity = call_module(
        Vec::new(),
        InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(SymbolId::from_index(0)),
            args: Vec::new(),
        },
        Type::void(),
    );
    expect_invalid(&wrong_arity, "expects 1 argument");

    let unknown_target = module_of(vec![function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(99)),
                args: Vec::new(),
            })],
            ret_none(),
        )],
        Type::void(),
    )]);
    expect_invalid(&unknown_target, "unknown function symbol");

    let wrong_arg_type = call_module(
        Vec::new(),
        InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(SymbolId::from_index(0)),
            args: vec![Operand::Const(ConstValue::Bool(true))],
        },
        Type::void(),
    );
    expect_invalid(&wrong_arg_type, "does not match expected type");

    let destination_type = call_module(
        vec![local(Type::primitive(Primitive::I64), false)],
        InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::Function(SymbolId::from_index(0)),
            args: vec![Operand::Const(ConstValue::Int(1))],
        },
        Type::void(),
    );
    expect_invalid(&destination_type, "does not match return type");

    let local_callee = simple_function("callee", 0, Vec::new(), Type::void());
    let void_call_with_dest = module_of(vec![
        local_callee,
        function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            vec![local(Type::int(), false)],
            vec![block(
                vec![instruction(InstructionKind::Call {
                    dest: Some(lid(0)),
                    target: CallTarget::Function(SymbolId::from_index(0)),
                    args: Vec::new(),
                })],
                ret_none(),
            )],
            Type::void(),
        ),
    ]);
    expect_invalid(
        &void_call_with_dest,
        "void function `callee` has a destination",
    );

    let print_dest = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![block(
            vec![instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: CallTarget::Print,
                args: vec![Operand::Const(ConstValue::Int(1))],
            })],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(&module_of(vec![print_dest]), "`print` returns void");
}

#[test]
fn return_values_match_function_return_types() {
    let void_with_value = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            Vec::new(),
            TerminatorKind::Return {
                value: Some(Operand::Const(ConstValue::Int(1))),
            },
        )],
        Type::void(),
    );
    expect_invalid(
        &module_of(vec![void_with_value]),
        "void function returns a value",
    );

    let missing_value = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(Vec::new(), ret_none())],
        Type::int(),
    );
    expect_invalid(&module_of(vec![missing_value]), "returns without a value");

    let mismatched_value = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            Vec::new(),
            TerminatorKind::Return {
                value: Some(Operand::Const(ConstValue::Bool(true))),
            },
        )],
        Type::int(),
    );
    expect_invalid(
        &module_of(vec![mismatched_value]),
        "does not match expected type",
    );
}

#[test]
fn uninitialized_locals_are_rejected_and_all_path_initialization_is_accepted() {
    let uninitialized = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![block(
            Vec::new(),
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::int(),
    );
    expect_invalid(&module_of(vec![uninitialized]), "uninitialized local %0");

    let partial_init = function(
        "choose",
        Some(SymbolId::from_index(0)),
        vec![lid(0)],
        vec![local(Type::bool(), true), local(Type::int(), false)],
        vec![
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(0)),
                    then_block: bid(1),
                    else_block: bid(2),
                },
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(1),
                })],
                goto(3),
            ),
            block(Vec::new(), goto(3)),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Local(lid(1))),
                },
            ),
        ],
        Type::int(),
    );
    expect_invalid(
        &module_of(vec![partial_init.clone()]),
        "uninitialized local %1",
    );

    let mut fully_initialized = partial_init;
    fully_initialized.blocks[2]
        .instructions
        .push(instruction(InstructionKind::Const {
            dest: lid(1),
            value: ConstValue::Int(2),
        }));
    assert!(verify_module(&module_of(vec![fully_initialized])).is_ok());
}

#[test]
fn loops_require_initialization_on_every_path() {
    let loop_valid = function(
        "loop_valid",
        Some(SymbolId::from_index(0)),
        vec![lid(0)],
        vec![local(Type::bool(), true), local(Type::int(), false)],
        vec![
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(1),
                })],
                goto(1),
            ),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(0)),
                    then_block: bid(2),
                    else_block: bid(3),
                },
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(2),
                })],
                goto(1),
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Local(lid(1))),
                },
            ),
        ],
        Type::int(),
    );
    assert!(verify_module(&module_of(vec![loop_valid])).is_ok());

    let loop_partial = function(
        "loop_partial",
        Some(SymbolId::from_index(0)),
        vec![lid(0)],
        vec![local(Type::bool(), true), local(Type::int(), false)],
        vec![
            block(Vec::new(), goto(1)),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(0)),
                    then_block: bid(2),
                    else_block: bid(3),
                },
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(2),
                })],
                goto(1),
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Local(lid(1))),
                },
            ),
        ],
        Type::int(),
    );
    expect_invalid(&module_of(vec![loop_partial]), "uninitialized local %1");
}

#[test]
fn function_headers_reject_duplicates_bad_parameters_and_bad_locals() {
    let duplicate_name = module_of(vec![
        simple_function("main", 0, Vec::new(), Type::void()),
        simple_function("main", 1, Vec::new(), Type::void()),
    ]);
    expect_invalid(&duplicate_name, "duplicate function name");

    let duplicate_symbol = module_of(vec![
        simple_function("a", 0, Vec::new(), Type::void()),
        simple_function("b", 0, Vec::new(), Type::void()),
    ]);
    expect_invalid(&duplicate_symbol, "duplicate function symbol");

    let no_symbol = function(
        "main",
        None,
        Vec::new(),
        Vec::new(),
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![no_symbol]), "has no resolved symbol");

    let no_blocks = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Type::void(),
    );
    expect_invalid(&module_of(vec![no_blocks]), "has no basic blocks");

    let duplicate_param = function(
        "f",
        Some(SymbolId::from_index(0)),
        vec![lid(0), lid(0)],
        vec![local(Type::int(), true)],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![duplicate_param]), "listed more than once");

    let param_not_marked = function(
        "f",
        Some(SymbolId::from_index(0)),
        vec![lid(0)],
        vec![local(Type::int(), false)],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![param_not_marked]), "not marked `is_param`");

    let unlisted_param = function(
        "f",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), true)],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![unlisted_param]), "not listed in params");

    let undefined_param = function(
        "f",
        Some(SymbolId::from_index(0)),
        vec![lid(4)],
        vec![local(Type::int(), true)],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![undefined_param]), "not a defined local");

    let bad_local_type = function(
        "f",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::void(), false)],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    );
    expect_invalid(&module_of(vec![bad_local_type]), "invalid type `void`");

    let bad_return_type = function(
        "f",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(Vec::new(), ret_none())],
        Type::Error,
    );
    expect_invalid(&module_of(vec![bad_return_type]), "invalid return type");
}

#[test]
fn g1_identity_dead_read_skips_flow_but_not_operand_validation() {
    let mut module = module_of(vec![function(
        "read",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        vec![local(Type::int(), false)],
        vec![
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Const(ConstValue::Int(1))),
                },
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Local(lid(0))),
                },
            ),
        ],
        Type::int(),
    )]);
    verify_module(&module).unwrap();
    module.functions[0].blocks[0].terminator.kind = goto(1);
    expect_invalid(&module, "uninitialized local %0");
    module.functions[0].blocks[0].terminator.kind = TerminatorKind::Return {
        value: Some(Operand::Const(ConstValue::Int(1))),
    };
    module.functions[0].locals[0].ty = Type::bool();
    expect_invalid(
        &module,
        "type mismatch for local %0 in return value: expected `int`, found `bool`",
    );
}

#[test]
fn unreachable_blocks_are_allowed_but_still_type_checked() {
    let unreachable_ok = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(Vec::new(), ret_none()), block(Vec::new(), ret_none())],
        Type::void(),
    );
    assert!(verify_module(&module_of(vec![unreachable_ok])).is_ok());

    let unreachable_bad = function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Const(ConstValue::Int(1))),
                },
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(Operand::Const(ConstValue::Bool(true))),
                },
            ),
        ],
        Type::int(),
    );
    expect_invalid(
        &module_of(vec![unreachable_bad]),
        "does not match expected type",
    );
}

#[test]
fn move_and_drop_consume_their_source_locals() {
    // Use after move: MakeString a; Move b <- a; print(a).
    let use_after_move = void_fn_with(
        Vec::new(),
        vec![string_local(), string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(0))],
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&use_after_move, "moved-from local %0");

    // The R2 example: MakeString a; Move b <- a; Drop a; Drop b must not
    // reach native code with two frees of one pointer.
    let drop_after_move = void_fn_with(
        Vec::new(),
        vec![string_local(), string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                }),
                instruction(InstructionKind::Drop { local: lid(0) }),
                instruction(InstructionKind::Drop { local: lid(1) }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&drop_after_move, "drop of moved-from local %0");

    // Double drop.
    let double_drop = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Drop { local: lid(0) }),
                instruction(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&double_drop, "drop of moved-from local %0");

    // Read after drop.
    let read_after_drop = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Drop { local: lid(0) }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(0))],
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&read_after_drop, "moved-from local %0");

    // Moving from an already moved-from source is also a consumed read.
    let move_after_move = void_fn_with(
        Vec::new(),
        vec![string_local(), string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                }),
                instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&move_after_move, "moved-from local %0");

    // Valid control: move, then reinitialize the source before any use.
    let reinit = void_fn_with(
        Vec::new(),
        vec![string_local(), string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                }),
                make_string(0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(0))],
                }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(1))],
                }),
                instruction(InstructionKind::Drop { local: lid(1) }),
                instruction(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
    );
    assert!(
        verify_module(&reinit).is_ok(),
        "{:?}",
        verify_module(&reinit)
    );
}

#[test]
fn consumed_on_one_branch_is_rejected_at_the_join() {
    let branch = |then_instructions: Vec<Instruction>| {
        void_fn_with(
            vec![lid(0)],
            vec![local(Type::bool(), true), string_local(), string_local()],
            vec![
                block(
                    vec![make_string(1)],
                    TerminatorKind::Branch {
                        condition: Operand::Local(lid(0)),
                        then_block: bid(1),
                        else_block: bid(2),
                    },
                ),
                block(then_instructions, goto(3)),
                block(Vec::new(), goto(3)),
                block(
                    vec![instruction(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::Print,
                        args: vec![Operand::Local(lid(1))],
                    })],
                    ret_none(),
                ),
            ],
        )
    };
    let moved_on_branch = branch(vec![instruction(InstructionKind::Move {
        dest: lid(2),
        source: lid(1),
    })]);
    expect_invalid(&moved_on_branch, "moved-from local %1");

    // Valid control: the moving branch reinitializes the local before
    // the join, so the post-join read is live on every path.
    let reinit_on_branch = branch(vec![
        instruction(InstructionKind::Move {
            dest: lid(2),
            source: lid(1),
        }),
        make_string(1),
    ]);
    assert!(
        verify_module(&reinit_on_branch).is_ok(),
        "{:?}",
        verify_module(&reinit_on_branch)
    );

    // Loop head join: the back edge consumed %1 without reinitializing
    // it, so the post-loop read is rejected even though the zero-trip
    // entry path still holds the value.
    let loop_consumed = void_fn_with(
        vec![lid(0)],
        vec![local(Type::bool(), true), string_local(), string_local()],
        vec![
            block(vec![make_string(1)], goto(1)),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(0)),
                    then_block: bid(2),
                    else_block: bid(3),
                },
            ),
            block(
                vec![instruction(InstructionKind::Move {
                    dest: lid(2),
                    source: lid(1),
                })],
                goto(1),
            ),
            block(
                vec![instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(1))],
                })],
                ret_none(),
            ),
        ],
    );
    expect_invalid(&loop_consumed, "moved-from local %1");
}

#[test]
fn move_and_drop_of_borrowed_or_parameter_locals_are_rejected() {
    let string_ty = Type::primitive(Primitive::String);

    let move_param = void_fn_with(
        vec![lid(0)],
        vec![local(string_ty, true), string_local()],
        vec![block(
            vec![instruction(InstructionKind::Move {
                dest: lid(1),
                source: lid(0),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&move_param, "borrowed parameter");

    let drop_param = void_fn_with(
        vec![lid(0)],
        vec![local(string_ty, true)],
        vec![block(
            vec![instruction(InstructionKind::Drop { local: lid(0) })],
            ret_none(),
        )],
    );
    expect_invalid(&drop_param, "borrowed parameter");

    let borrowed = || local_flags(string_ty, "borrowed", false, true);
    let move_borrowed = void_fn_with(
        Vec::new(),
        vec![borrowed(), string_local()],
        vec![block(
            vec![instruction(InstructionKind::Move {
                dest: lid(1),
                source: lid(0),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&move_borrowed, "borrowed local");

    let drop_borrowed = void_fn_with(
        Vec::new(),
        vec![borrowed()],
        vec![block(
            vec![instruction(InstructionKind::Drop { local: lid(0) })],
            ret_none(),
        )],
    );
    expect_invalid(&drop_borrowed, "borrowed local");
}

#[test]
fn flag_guarded_drops_still_verify() {
    // Compiler-generated pattern (mirroring emit_conditional_drop): a
    // $flag_N branch guards a block holding exactly `Drop %N` and the
    // flag clear, including when the flag is false and the local was
    // never initialized on that path.
    for flag_value in [true, false] {
        let mut prelude = Vec::new();
        if flag_value {
            // Flag true is only sound once the local is live.
            prelude.push(make_string(0));
        }
        prelude.push(instruction(InstructionKind::Const {
            dest: lid(1),
            value: ConstValue::Bool(flag_value),
        }));
        let guarded = void_fn_with(
            Vec::new(),
            vec![
                string_local(),
                local_flags(Type::bool(), "$flag_0", false, false),
            ],
            vec![
                block(
                    prelude,
                    TerminatorKind::Branch {
                        condition: Operand::Local(lid(1)),
                        then_block: bid(1),
                        else_block: bid(2),
                    },
                ),
                block(
                    vec![
                        instruction(InstructionKind::Drop { local: lid(0) }),
                        instruction(InstructionKind::Const {
                            dest: lid(1),
                            value: ConstValue::Bool(false),
                        }),
                    ],
                    goto(2),
                ),
                block(Vec::new(), ret_none()),
            ],
        );
        assert!(
            verify_module(&guarded).is_ok(),
            "flag={flag_value}: {:?}",
            verify_module(&guarded)
        );
    }

    // Unknown-flag join: one branch initializes the local and sets the
    // flag, the other clears it without initializing. At the guarded
    // drop the local is not definitely live, so only the proven
    // flag/local correlation admits the drop. The local is then
    // reinitialized and dropped through a second guarded edge whose
    // provenance was re-established by the reinitialization.
    let unknown_flag_join = void_fn_with(
        vec![lid(2)],
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
            local(Type::bool(), true),
        ],
        vec![
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(2)),
                    then_block: bid(1),
                    else_block: bid(2),
                },
            ),
            block(
                vec![
                    make_string(0),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(true),
                    }),
                ],
                goto(3),
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Bool(false),
                })],
                goto(3),
            ),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(4),
                    else_block: bid(5),
                },
            ),
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(5),
            ),
            block(
                vec![
                    make_string(0),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(true),
                    }),
                ],
                goto(6),
            ),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(7),
                    else_block: bid(8),
                },
            ),
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(8),
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    assert!(
        verify_module(&unknown_flag_join).is_ok(),
        "{:?}",
        verify_module(&unknown_flag_join)
    );
}

#[test]
fn forged_and_repeated_flag_guarded_drops_are_rejected() {
    // Forged flag: `$flag_0 = true` while %0 was never initialized.
    // The flag name alone earns no exemption.
    let forged = void_fn_with(
        Vec::new(),
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
        ],
        vec![
            block(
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
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(2),
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    expect_invalid(&forged, "uninitialized local %0 in drop");

    // Alternate predecessor: the drop block is also reached by a Goto
    // from a path that never initialized the local, so it cannot
    // inherit the branch guard's exemption.
    let alternate_pred = void_fn_with(
        vec![lid(2)],
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
            local(Type::bool(), true),
        ],
        vec![
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(2)),
                    then_block: bid(1),
                    else_block: bid(2),
                },
            ),
            block(
                vec![
                    make_string(0),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(true),
                    }),
                ],
                goto(3),
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Bool(false),
                })],
                goto(5),
            ),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(5),
                    else_block: bid(4),
                },
            ),
            block(Vec::new(), ret_none()),
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(4),
            ),
        ],
    );
    expect_invalid(&alternate_pred, "uninitialized local %0 in drop");

    // Repeated drops inside one guarded block: the block is not the
    // exact single-Drop-plus-flag-clear pattern.
    let repeated_in_block = void_fn_with(
        Vec::new(),
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
        ],
        vec![
            block(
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
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Drop { local: lid(0) }),
                ],
                goto(2),
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    expect_invalid(&repeated_in_block, "uninitialized local %0 in drop");

    // Repeated drops across two guard blocks without the flag clear
    // (the old name-only pattern): neither block qualifies.
    let repeated_across_blocks = void_fn_with(
        Vec::new(),
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
        ],
        vec![
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Bool(true),
                })],
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(1),
                    else_block: bid(4),
                },
            ),
            block(
                vec![instruction(InstructionKind::Drop { local: lid(0) })],
                goto(2),
            ),
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(3),
                    else_block: bid(4),
                },
            ),
            block(
                vec![instruction(InstructionKind::Drop { local: lid(0) })],
                goto(4),
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    expect_invalid(&repeated_across_blocks, "uninitialized local %0 in drop");

    // Repeated drops across two exact pattern blocks: the second sets
    // the flag true again after the first drop consumed the local,
    // with no reinitialization, so its provenance is forged.
    let repeated_after_drop = void_fn_with(
        Vec::new(),
        vec![
            string_local(),
            local_flags(Type::bool(), "$flag_0", false, false),
        ],
        vec![
            block(
                vec![
                    make_string(0),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(true),
                    }),
                ],
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(1),
                    else_block: bid(4),
                },
            ),
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(2),
            ),
            block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Bool(true),
                })],
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(3),
                    else_block: bid(4),
                },
            ),
            block(
                vec![
                    instruction(InstructionKind::Drop { local: lid(0) }),
                    instruction(InstructionKind::Const {
                        dest: lid(1),
                        value: ConstValue::Bool(false),
                    }),
                ],
                goto(4),
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    expect_invalid(&repeated_after_drop, "drop of moved-from local %0");
}

#[test]
fn handle_stores_consume_their_value_and_reject_borrowed_transfers() {
    let string_ty = Type::primitive(Primitive::String);
    let holder_symbol = SymbolId::from_index(0);
    let holder_struct = MirStruct {
        symbol: holder_symbol,
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "text".to_owned(),
            ty: string_ty,
            offset: 0,
        }],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    };
    let holder_ty = Type::Struct(holder_symbol);
    let array_ty = Type::Array {
        element: ArrayElement::Primitive(Primitive::String),
        length: 2,
    };

    // MakeString a; StructAlloc h; FieldStore h.text = a; Drop a; Drop h
    // would free a's string twice in native code.
    let field_store_drop = MirModule {
        enums: Vec::new(),
        structs: vec![holder_struct.clone()],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            vec![local(holder_ty, false), string_local()],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: holder_symbol,
                    }),
                    make_string(1),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: holder_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    instruction(InstructionKind::Drop { local: lid(1) }),
                    instruction(InstructionKind::Drop { local: lid(0) }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(&field_store_drop, "drop of moved-from local %1");

    // A read of the stored-from local is likewise rejected.
    let field_store_read = MirModule {
        enums: Vec::new(),
        structs: vec![holder_struct.clone()],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            vec![local(holder_ty, false), string_local()],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: holder_symbol,
                    }),
                    make_string(1),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: holder_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    instruction(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::Print,
                        args: vec![Operand::Local(lid(1))],
                    }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(&field_store_read, "moved-from local %1");

    // IndexStore consumes a string element value the same way.
    let index_store_drop = void_fn_with(
        Vec::new(),
        vec![local(array_ty, false), string_local()],
        vec![block(
            vec![
                instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::String),
                    length: 2,
                }),
                make_string(1),
                instruction(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: Operand::Local(lid(1)),
                }),
                instruction(InstructionKind::Drop { local: lid(1) }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&index_store_drop, "drop of moved-from local %1");

    // Borrowed handle transfers: storing a parameter's string into a
    // field or element would move out of the borrow.
    let borrowed_field = MirModule {
        enums: Vec::new(),
        structs: vec![holder_struct.clone()],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(1)),
            vec![lid(1)],
            vec![local(holder_ty, false), local(string_ty, true)],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: holder_symbol,
                    }),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: holder_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(&borrowed_field, "borrowed parameter local %1");

    let borrowed_index = void_fn_with(
        vec![lid(1)],
        vec![local(array_ty, false), local(string_ty, true)],
        vec![block(
            vec![
                instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::String),
                    length: 2,
                }),
                instruction(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: Operand::Local(lid(1)),
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&borrowed_index, "borrowed parameter local %1");

    // Valid controls: storing a handle transfers it (the aggregate is
    // dropped, the stored-from local is not), and Copy stores leave
    // their source usable.
    let valid_field = MirModule {
        enums: Vec::new(),
        structs: vec![holder_struct.clone()],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            vec![local(holder_ty, false), string_local()],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: holder_symbol,
                    }),
                    make_string(1),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: holder_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    instruction(InstructionKind::Drop { local: lid(0) }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    assert!(
        verify_module(&valid_field).is_ok(),
        "{:?}",
        verify_module(&valid_field)
    );

    let valid_index = void_fn_with(
        Vec::new(),
        vec![local(array_ty, false), string_local()],
        vec![block(
            vec![
                instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::String),
                    length: 2,
                }),
                make_string(1),
                instruction(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: Operand::Local(lid(1)),
                }),
                instruction(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
    );
    assert!(
        verify_module(&valid_index).is_ok(),
        "{:?}",
        verify_module(&valid_index)
    );

    // Copy store: an int element source remains readable afterwards.
    let int_array_ty = Type::Array {
        element: ArrayElement::Primitive(Primitive::Int),
        length: 2,
    };
    let copy_store = void_fn_with(
        Vec::new(),
        vec![local(int_array_ty, false), local(Type::int(), false)],
        vec![block(
            vec![
                instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::Int),
                    length: 2,
                }),
                instruction(InstructionKind::Const {
                    dest: lid(1),
                    value: ConstValue::Int(5),
                }),
                instruction(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: Operand::Local(lid(1)),
                }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(1))],
                }),
            ],
            ret_none(),
        )],
    );
    assert!(
        verify_module(&copy_store).is_ok(),
        "{}",
        verify_module(&copy_store)
            .err()
            .map(|diagnostics| diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.clone())
                .collect::<Vec<_>>()
                .join("; "))
            .unwrap_or_default()
    );

    // Copyable aggregate store in lowered shape: a Copy temp carries
    // the value into the field, the store consumes the temp, and the
    // original source remains owned and droppable.
    let inner_symbol = SymbolId::from_index(10);
    let copy_holder_symbol = SymbolId::from_index(11);
    let copyable_store = MirModule {
        enums: Vec::new(),
        structs: vec![
            MirStruct {
                symbol: inner_symbol,
                name: "Inner".to_owned(),
                fields: vec![MirField {
                    name: "n".to_owned(),
                    ty: Type::int(),
                    offset: 0,
                }],
                copyable: true,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
            },
            MirStruct {
                symbol: copy_holder_symbol,
                name: "HolderC".to_owned(),
                fields: vec![MirField {
                    name: "inner".to_owned(),
                    ty: Type::Struct(inner_symbol),
                    offset: 0,
                }],
                copyable: true,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
            },
        ],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(12)),
            Vec::new(),
            vec![
                local(Type::Struct(inner_symbol), false),
                local(Type::Struct(inner_symbol), false),
                local(Type::Struct(copy_holder_symbol), false),
                local(Type::int(), false),
            ],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: inner_symbol,
                    }),
                    instruction(InstructionKind::Const {
                        dest: lid(3),
                        value: ConstValue::Int(7),
                    }),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: inner_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(3)),
                    }),
                    instruction(InstructionKind::Copy {
                        dest: lid(1),
                        source: Operand::Local(lid(0)),
                    }),
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: copy_holder_symbol,
                    }),
                    instruction(InstructionKind::FieldStore {
                        object: lid(2),
                        struct_symbol: copy_holder_symbol,
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    instruction(InstructionKind::Drop { local: lid(2) }),
                    instruction(InstructionKind::Drop { local: lid(0) }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    assert!(
        verify_module(&copyable_store).is_ok(),
        "{:?}",
        verify_module(&copyable_store)
    );
}

#[test]
fn raw_string_constants_are_rejected_in_executable_positions() {
    let string_ty = Type::primitive(Primitive::String);
    let raw = || Operand::Const(ConstValue::String("hi".to_owned()));

    // Const destination.
    let const_dest = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![instruction(InstructionKind::Const {
                dest: lid(0),
                value: ConstValue::String("hi".to_owned()),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&const_dest, "raw string constant");

    // Direct print operand.
    let print_arg = void_fn_with(
        Vec::new(),
        Vec::new(),
        vec![block(
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Print,
                args: vec![raw()],
            })],
            ret_none(),
        )],
    );
    expect_invalid(&print_arg, "raw string constant");

    // Direct return operand.
    let return_arg = module_of(vec![function(
        "main",
        Some(SymbolId::from_index(0)),
        Vec::new(),
        Vec::new(),
        vec![block(
            Vec::new(),
            TerminatorKind::Return { value: Some(raw()) },
        )],
        string_ty,
    )]);
    expect_invalid(&return_arg, "raw string constant");

    // Direct call argument.
    let callee = simple_function("callee", 0, vec![local(string_ty, true)], Type::void());
    let call_arg = module_of(vec![
        callee,
        function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            Vec::new(),
            vec![block(
                vec![instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(0)),
                    args: vec![raw()],
                })],
                ret_none(),
            )],
            Type::void(),
        ),
    ]);
    expect_invalid(&call_arg, "raw string constant");

    // Clone source.
    let clone_source = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![instruction(InstructionKind::Clone {
                dest: lid(0),
                source: raw(),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&clone_source, "raw string constant");

    // Binary operand (string concatenation).
    let binary_operand = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Add,
                operand_ty: string_ty,
                lhs: raw(),
                rhs: raw(),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&binary_operand, "raw string constant");

    // Field store value.
    let struct_symbol = SymbolId::from_index(0);
    let field_store = MirModule {
        enums: Vec::new(),
        structs: vec![MirStruct {
            symbol: struct_symbol,
            name: "Holder".to_owned(),
            fields: vec![MirField {
                name: "text".to_owned(),
                ty: string_ty,
                offset: 0,
            }],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        }],
        functions: vec![function(
            "main",
            Some(SymbolId::from_index(1)),
            Vec::new(),
            vec![local(Type::Struct(struct_symbol), false)],
            vec![block(
                vec![
                    instruction(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol,
                    }),
                    instruction(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol,
                        field_index: 0,
                        value: raw(),
                    }),
                ],
                ret_none(),
            )],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(&field_store, "raw string constant");

    // Index store value.
    let array_ty = Type::Array {
        element: ArrayElement::Primitive(Primitive::String),
        length: 2,
    };
    let index_store = void_fn_with(
        Vec::new(),
        vec![local(array_ty, false)],
        vec![block(
            vec![
                instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::String),
                    length: 2,
                }),
                instruction(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: raw(),
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&index_store, "raw string constant");

    // Copy source.
    let copy_source = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![instruction(InstructionKind::Copy {
                dest: lid(0),
                source: raw(),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&copy_source, "raw string constant");

    // Unary operand.
    let unary_operand = void_fn_with(
        Vec::new(),
        vec![local(Type::bool(), false)],
        vec![block(
            vec![instruction(InstructionKind::Unary {
                dest: lid(0),
                op: UnaryOp::Not,
                operand: raw(),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&unary_operand, "raw string constant");

    // Branch condition.
    let branch_condition = void_fn_with(
        Vec::new(),
        Vec::new(),
        vec![
            block(
                Vec::new(),
                TerminatorKind::Branch {
                    condition: raw(),
                    then_block: bid(1),
                    else_block: bid(1),
                },
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    expect_invalid(&branch_condition, "raw string constant");

    // Valid control: a MakeString-owned handle prints and drops cleanly.
    let valid = void_fn_with(
        Vec::new(),
        vec![string_local()],
        vec![block(
            vec![
                make_string(0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(lid(0))],
                }),
                instruction(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
    );
    assert!(verify_module(&valid).is_ok(), "{:?}", verify_module(&valid));
}

#[test]
fn lowered_parameter_modes_are_recorded_and_verify() {
    let module = lower_source(concat!(
        "fn increment(mut n: int):\n",
        "    n += 1\n",
        "fn consume(take s: string):\n",
        "    print(s)\n",
        "fn read_it(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    increment(mut n)\n",
        "    let s = \"x\"\n",
        "    read_it(s)\n",
        "    consume(move s)\n",
    ));
    let by_name = |name: &str| {
        module
            .functions
            .iter()
            .find(|function| function.name == name)
            .expect("function present")
    };
    let modes = |name: &str| {
        let function = by_name(name);
        function
            .params
            .iter()
            .map(|param| function.locals[param.index()].param_mode)
            .collect::<Vec<_>>()
    };
    assert_eq!(modes("increment"), vec![ParamMode::Mut]);
    assert_eq!(modes("consume"), vec![ParamMode::Take]);
    assert_eq!(modes("read_it"), vec![ParamMode::Read]);
    // The take call in main is fed by an explicit Move of the caller's
    // binding into a fresh temporary.
    let main = by_name("main");
    let has_take_move = main.blocks.iter().any(|block| {
        block.instructions.iter().any(|instruction| {
            matches!(&instruction.kind, InstructionKind::Move { .. })
                && block.instructions.iter().any(|other| {
                    matches!(
                        &other.kind,
                        InstructionKind::Call {
                            target: CallTarget::Function(symbol),
                            ..
                        } if *symbol == by_name("consume").symbol.unwrap()
                    )
                })
        })
    });
    assert!(has_take_move, "take argument must lower through a Move");
    assert!(verify_module(&module).is_ok());
}

fn move_param_module(mode: ParamMode) -> MirModule {
    void_fn_with(
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), mode),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![block(
            vec![instruction(InstructionKind::Move {
                dest: lid(1),
                source: lid(0),
            })],
            ret_none(),
        )],
    )
}

#[test]
fn verifier_allows_moving_take_parameters_only() {
    assert!(verify_module(&move_param_module(ParamMode::Take)).is_ok());
    expect_invalid(
        &move_param_module(ParamMode::Read),
        "cannot move out of borrowed parameter",
    );
    expect_invalid(
        &move_param_module(ParamMode::Mut),
        "cannot move out of borrowed parameter",
    );
}

#[test]
fn verifier_rejects_dropping_read_parameters_but_allows_take() {
    let drop_module = |mode: ParamMode| {
        void_fn_with(
            vec![lid(0)],
            vec![param_local(Type::primitive(Primitive::String), mode)],
            vec![block(
                vec![instruction(InstructionKind::Drop { local: lid(0) })],
                ret_none(),
            )],
        )
    };
    assert!(verify_module(&drop_module(ParamMode::Take)).is_ok());
    expect_invalid(
        &drop_module(ParamMode::Read),
        "cannot drop borrowed parameter",
    );
}

#[test]
fn verifier_rejects_inconsistent_mode_metadata() {
    // Non-parameter local carrying a parameter mode.
    let mut stray = local(Type::int(), false);
    stray.param_mode = ParamMode::Mut;
    expect_invalid(
        &void_fn_with(vec![], vec![stray], vec![block(vec![], ret_none())]),
        "inconsistent mode metadata",
    );
    // Parameter local also marked borrowed.
    let mut borrowed_param = param_local(Type::int(), ParamMode::Read);
    borrowed_param.is_borrowed = true;
    expect_invalid(
        &void_fn_with(
            vec![lid(0)],
            vec![borrowed_param],
            vec![block(vec![], ret_none())],
        ),
        "inconsistent mode metadata",
    );
}

#[test]
fn verifier_rejects_nonlocal_take_argument() {
    let callee = simple_function(
        "take_it",
        1,
        vec![param_local(Type::int(), ParamMode::Take)],
        Type::void(),
    );
    let main = main_function(
        vec![],
        vec![],
        vec![block(
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(1)),
                args: vec![Operand::Const(ConstValue::Int(1))],
            })],
            ret_none(),
        )],
    );
    expect_invalid(&module_of(vec![main, callee]), "is not a local");
}

#[test]
fn verifier_rejects_conflicting_duplicate_call_arguments() {
    let callee = simple_function(
        "both_mut",
        1,
        vec![
            param_local(Type::int(), ParamMode::Mut),
            param_local(Type::int(), ParamMode::Mut),
        ],
        Type::void(),
    );
    let main = main_function(
        vec![],
        vec![local(Type::int(), false)],
        vec![block(
            vec![
                instruction(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Int(1),
                }),
                borrow_mut(0, 0),
                borrow_mut(1, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
                }),
                end_borrow(1, 0),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&module_of(vec![main, callee]), "conflicting arguments");
}

#[test]
fn verifier_rejects_mut_argument_through_read_parameter() {
    let callee = simple_function(
        "mut_it",
        1,
        vec![param_local(Type::int(), ParamMode::Mut)],
        Type::void(),
    );
    let main = main_function(
        vec![lid(0)],
        vec![param_local(Type::int(), ParamMode::Read)],
        vec![block(
            vec![
                borrow_mut(0, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0))],
                }),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&module_of(vec![main, callee]), "read-only parameter");
}

#[test]
fn verifier_rejects_call_destination_aliasing_a_mut_argument() {
    let callee = simple_function(
        "mut_it",
        1,
        vec![param_local(Type::int(), ParamMode::Mut)],
        Type::int(),
    );
    let main = main_function(
        vec![],
        vec![local(Type::int(), false)],
        vec![block(
            vec![
                instruction(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Int(1),
                }),
                borrow_mut(0, 0),
                instruction(InstructionKind::Call {
                    dest: Some(lid(0)),
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0))],
                }),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&module_of(vec![main, callee]), "aliases a mut argument");
}

#[test]
fn verifier_enforces_mut_parameters_live_at_return() {
    let string_ty = Type::primitive(Primitive::String);
    // Drop without reinitialization: stale copy-back is rejected.
    let dead = void_fn_with(
        vec![lid(0)],
        vec![param_local(string_ty, ParamMode::Mut)],
        vec![block(
            vec![instruction(InstructionKind::Drop { local: lid(0) })],
            ret_none(),
        )],
    );
    expect_invalid(&dead, "not live at return");

    // Drop followed by reinitialization is a real replacement: accepted.
    let replaced = void_fn_with(
        vec![lid(0)],
        vec![
            param_local(string_ty, ParamMode::Mut),
            local(string_ty, false),
        ],
        vec![block(
            vec![
                make_string(1),
                instruction(InstructionKind::Drop { local: lid(0) }),
                instruction(InstructionKind::Move {
                    dest: lid(0),
                    source: lid(1),
                }),
            ],
            ret_none(),
        )],
    );
    assert!(
        verify_module(&replaced).is_ok(),
        "{:?}",
        verify_module(&replaced)
    );

    // Drop on only one branch: the join is not live at the return.
    let branched = void_fn_with(
        vec![lid(0), lid(1)],
        vec![
            param_local(string_ty, ParamMode::Mut),
            param_local(Type::bool(), ParamMode::Read),
        ],
        vec![
            block(
                vec![],
                TerminatorKind::Branch {
                    condition: Operand::Local(lid(1)),
                    then_block: bid(1),
                    else_block: bid(2),
                },
            ),
            block(
                vec![instruction(InstructionKind::Drop { local: lid(0) })],
                goto(2),
            ),
            block(vec![], ret_none()),
        ],
    );
    expect_invalid(&branched, "not live at return");
}

#[test]
fn verifier_rejects_receiver_replacement_in_mir() {
    let string_ty = Type::primitive(Primitive::String);
    // Writing the receiver local (replacement) is rejected.
    let replaced = void_fn_with(
        vec![lid(0)],
        vec![
            param_local(string_ty, ParamMode::MutReceiver),
            local(string_ty, false),
        ],
        vec![block(
            vec![
                make_string(1),
                instruction(InstructionKind::Move {
                    dest: lid(0),
                    source: lid(1),
                }),
            ],
            ret_none(),
        )],
    );
    expect_invalid(&replaced, "cannot replace receiver");
    // Dropping the receiver is rejected too.
    let dropped = void_fn_with(
        vec![lid(0)],
        vec![param_local(string_ty, ParamMode::MutReceiver)],
        vec![block(
            vec![instruction(InstructionKind::Drop { local: lid(0) })],
            ret_none(),
        )],
    );
    expect_invalid(&dropped, "cannot drop receiver");
}

#[test]
fn verifier_rejects_inconsistent_mutable_metadata() {
    // `mut` parameter whose local is not marked mutable.
    let mut mismatched = param_local(Type::int(), ParamMode::Mut);
    mismatched.mutable = false;
    expect_invalid(
        &void_fn_with(
            vec![lid(0)],
            vec![mismatched],
            vec![block(vec![], ret_none())],
        ),
        "inconsistent mode metadata",
    );
    // Receiver mode outside position 0.
    expect_invalid(
        &void_fn_with(
            vec![lid(0), lid(1)],
            vec![
                param_local(Type::int(), ParamMode::Read),
                param_local(Type::int(), ParamMode::MutReceiver),
            ],
            vec![block(vec![], ret_none())],
        ),
        "inconsistent mode metadata",
    );
}

#[test]
fn verifier_rejects_borrowed_and_const_mut_arguments() {
    let callee = simple_function(
        "mut_it",
        1,
        vec![param_local(Type::int(), ParamMode::Mut)],
        Type::void(),
    );
    // Borrowed temporary as an ordinary `mut` argument.
    let borrowed_main = main_function(
        vec![],
        vec![local_flags(Type::int(), "borrowed", false, true)],
        vec![block(
            vec![
                borrow_mut(0, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0))],
                }),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
    );
    expect_invalid(
        &module_of(vec![borrowed_main, callee.clone()]),
        "cannot use borrowed local",
    );
    // Constant as a `mut` argument.
    let const_main = main_function(
        vec![],
        vec![],
        vec![block(
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(1)),
                args: vec![Operand::Const(ConstValue::Int(1))],
            })],
            ret_none(),
        )],
    );
    expect_invalid(
        &module_of(vec![const_main, callee.clone()]),
        "is not a local",
    );
    // `mut` through a `take` parameter of the caller.
    let take_main = main_function(
        vec![lid(0)],
        vec![param_local(Type::int(), ParamMode::Take)],
        vec![block(
            vec![
                borrow_mut(0, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0))],
                }),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
    );
    expect_invalid(
        &module_of(vec![take_main, callee]),
        "cannot mutably borrow read-only parameter",
    );
}

#[test]
fn verifier_accepts_handwritten_read_borrow_window() {
    let string_ty = Type::primitive(Primitive::String);
    let callee = simple_function("read_it", 0, vec![local(string_ty, true)], Type::void());
    let main = function(
        "main",
        Some(SymbolId::from_index(1)),
        Vec::new(),
        vec![local(string_ty, false)],
        vec![block(
            vec![
                make_string(0),
                borrow(0, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(0)),
                    args: vec![Operand::Local(lid(0))],
                }),
                end_borrow(0, 0),
                instruction(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    assert!(verify_module(&module_of(vec![callee, main])).is_ok());
}

#[test]
fn verifier_allows_duplicate_read_arguments() {
    let callee = simple_function(
        "read_twice",
        1,
        vec![
            param_local(Type::int(), ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
        ],
        Type::void(),
    );
    let main = main_function(
        vec![],
        vec![local(Type::int(), false)],
        vec![block(
            vec![
                instruction(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Int(1),
                }),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(SymbolId::from_index(1)),
                    args: vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
                }),
            ],
            ret_none(),
        )],
    );
    assert!(verify_module(&module_of(vec![main, callee])).is_ok());
}

fn array_ty(length: usize) -> Type {
    Type::Array {
        element: ArrayElement::Primitive(Primitive::Int),
        length,
    }
}

fn everyday_call_main(
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    instructions: Vec<Instruction>,
) -> MirModule {
    module_of(vec![main_function(
        params,
        locals,
        vec![block(instructions, ret_none())],
    )])
}

#[test]
fn verifier_accepts_well_formed_len_and_to_string_calls() {
    let len_module = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(array_ty(3), ParamMode::Read),
            local(Type::int(), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::ArrayLen,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    assert!(
        verify_module(&len_module).is_ok(),
        "{:?}",
        verify_module(&len_module)
    );

    let to_string_module = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(Type::int(), ParamMode::Read),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![
            instruction(InstructionKind::Call {
                dest: Some(lid(1)),
                target: CallTarget::IntToString,
                args: vec![Operand::Local(lid(0))],
            }),
            instruction(InstructionKind::Drop { local: lid(1) }),
        ],
    );
    assert!(
        verify_module(&to_string_module).is_ok(),
        "{:?}",
        verify_module(&to_string_module)
    );
}

#[test]
fn verifier_rejects_malformed_len_calls() {
    // Argument is not an array.
    let int_arg = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(Type::int(), ParamMode::Read),
            local(Type::int(), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::ArrayLen,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&int_arg, "`len` argument is not a fixed-size array");
    // Constant argument cannot be an array handle.
    let const_arg = everyday_call_main(
        vec![],
        vec![local(Type::int(), false)],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(0)),
            target: CallTarget::ArrayLen,
            args: vec![Operand::Const(ConstValue::Int(3))],
        })],
    );
    expect_invalid(&const_arg, "`len` argument is not a fixed-size array");
    // Arity.
    for args in [
        Vec::new(),
        vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
    ] {
        let arity = everyday_call_main(
            vec![lid(0)],
            vec![
                param_local(array_ty(2), ParamMode::Read),
                local(Type::int(), false),
            ],
            vec![instruction(InstructionKind::Call {
                dest: Some(lid(1)),
                target: CallTarget::ArrayLen,
                args,
            })],
        );
        expect_invalid(&arity, "`len` expects 1 argument");
    }
    // Destination type.
    let wrong_dest = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(array_ty(2), ParamMode::Read),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::ArrayLen,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&wrong_dest, "`len` destination must be int");
    // Uninitialized array argument.
    let uninit = everyday_call_main(
        vec![],
        vec![local(array_ty(2), false), local(Type::int(), false)],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::ArrayLen,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&uninit, "uninitialized local %0 in len array");
}

#[test]
fn verifier_rejects_malformed_to_string_calls() {
    // Argument type.
    let bool_arg = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::Buffer), ParamMode::Read),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::IntToString,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&bool_arg, "to_string argument");
    // Arity.
    let arity = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(Type::int(), ParamMode::Read),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::IntToString,
            args: Vec::new(),
        })],
    );
    expect_invalid(&arity, "`to_string` expects 1 argument");
    // Destination type.
    let wrong_dest = everyday_call_main(
        vec![lid(0)],
        vec![
            param_local(Type::int(), ParamMode::Read),
            local(Type::int(), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::IntToString,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&wrong_dest, "`to_string` destination must be string");
    // Uninitialized argument.
    let uninit = everyday_call_main(
        vec![],
        vec![
            local(Type::int(), false),
            local(Type::primitive(Primitive::String), false),
        ],
        vec![instruction(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::IntToString,
            args: vec![Operand::Local(lid(0))],
        })],
    );
    expect_invalid(&uninit, "uninitialized local %0 in to_string argument");
}
