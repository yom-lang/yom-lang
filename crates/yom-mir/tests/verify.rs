//! MIR verifier tests: valid CFG acceptance and malformed-MIR rejection.

mod common;

use common::{fixture, lower_source};
use yom_diagnostics::DiagnosticCode;
use yom_hir::UnaryOp;
use yom_mir::{
    BasicBlock, BinaryOp, BlockId, CallTarget, ConstValue, Instruction, InstructionKind, LocalId,
    MirFunction, MirLocal, MirModule, Operand, Terminator, TerminatorKind, TrapKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Primitive, Type};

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
        vec![local(Type::bool(), false)],
        vec![block(
            vec![instruction(InstructionKind::Binary {
                dest: lid(0),
                op: BinaryOp::Lt,
                operand_ty: Type::primitive(Primitive::String),
                lhs: Operand::Const(ConstValue::String("a".to_owned())),
                rhs: Operand::Const(ConstValue::String("b".to_owned())),
            })],
            TerminatorKind::Return {
                value: Some(Operand::Local(lid(0))),
            },
        )],
        Type::bool(),
    );
    expect_invalid(
        &module_of(vec![string_ordering]),
        "not valid for operand type `string`",
    );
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
