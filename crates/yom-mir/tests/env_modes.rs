//! `std.env` intrinsic lowering tests (ADR-029 argument-bindings
//! checkpoint): `CallTarget::Env` calls take the ordinary
//! function-call path in MIR lowering, so the descriptor modes
//! from `EnvOp::modes` produce the normal P3.01 argument handling
//! and P3.02 borrow-marker windows — `BorrowMut` for `append`
//! slot 0, `Borrow` for the `count`/`at` shared `Arguments` slot,
//! matching `EndBorrow`s, a fresh `take` temporary for `append`
//! slot 1, a scalar snapshot for `at`'s index, and no markers for
//! `args`/`empty_args`.
//!
//! These tests assert lowered instruction windows only; they do
//! not call `verify_module` (structural grant/shape verification
//! of forged Env MIR is the verifier slice's fixture set).

use yom_hir::{
    CallTarget, HirBlock, HirExpr, HirExprKind, HirFunction, HirModule, HirParam, HirStmt,
    HirStmtKind, ParamMode,
};
use yom_mir::{InstructionKind, LocalId, MirFunction, Operand, lower_module};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{EnvOp, Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn sym(index: usize) -> SymbolId {
    SymbolId::from_index(index)
}

fn param(index: usize, name: &str, mode: ParamMode, ty: Type) -> HirParam {
    HirParam {
        symbol: sym(index),
        name: name.to_owned(),
        mode,
        ty,
        span: sp(),
    }
}

fn local_expr(index: usize, ty: Type) -> HirExpr {
    HirExpr {
        kind: HirExprKind::Local(sym(index)),
        ty,
        span: sp(),
    }
}

fn call_expr(target: CallTarget, args: Vec<HirExpr>, ty: Type) -> HirExpr {
    HirExpr {
        kind: HirExprKind::Call { target, args },
        ty,
        span: sp(),
    }
}

fn wrapped(kind: fn(Box<HirExpr>) -> HirExprKind, index: usize, ty: Type) -> HirExpr {
    HirExpr {
        kind: kind(Box::new(local_expr(index, ty))),
        ty,
        span: sp(),
    }
}

fn expr_stmt(expr: HirExpr) -> HirStmt {
    HirStmt {
        kind: HirStmtKind::Expr(expr),
        span: sp(),
    }
}

fn hir_function(
    index: usize,
    name: &str,
    params: Vec<HirParam>,
    return_type: Type,
    statements: Vec<HirStmt>,
) -> HirFunction {
    HirFunction {
        symbol: sym(index),
        name: name.to_owned(),
        is_pub: false,
        receiver: None,
        owner_struct: None,
        destruction_hook_for: None,
        params,
        return_type,
        contracts: Vec::new(),
        result_symbol: None,
        body: HirBlock {
            statements,
            span: sp(),
        },
        span: sp(),
    }
}

fn hir_module(functions: Vec<HirFunction>) -> HirModule {
    HirModule {
        instances: Vec::new(),
        imports: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        functions,
        tests: Vec::new(),
        span: sp(),
    }
}

fn local_named(function: &MirFunction, name: &str) -> LocalId {
    function
        .locals
        .iter()
        .position(|local| local.name == name)
        .map(LocalId::from_index)
        .unwrap_or_else(|| panic!("local `{name}` exists"))
}

fn find_env_call(
    function: &MirFunction,
    op: EnvOp,
) -> (usize, usize, Option<LocalId>, Vec<Operand>) {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Call { dest, target, args } = &instruction.kind
                && *target == CallTarget::Env(op)
            {
                return (block_index, instruction_index, *dest, args.clone());
            }
        }
    }
    panic!("EnvOp::{op:?} call exists");
}

#[test]
fn env_append_and_count_take_the_ordinary_call_window() {
    let arguments = Type::Arguments;
    let string = Type::primitive(Primitive::String);
    // `fn __env_append(mut args-like, take value-like) -> int` in
    // HIR shape: the params model the caller bindings the fixture
    // wrapper forwards (`mut args`, `move value`).
    let function = hir_function(
        10,
        "append_then_count",
        vec![
            param(100, "args", ParamMode::Mut, arguments),
            param(101, "value", ParamMode::Read, string),
        ],
        Type::int(),
        vec![
            expr_stmt(call_expr(
                CallTarget::Env(EnvOp::Append),
                vec![
                    wrapped(HirExprKind::MutArg, 100, arguments),
                    wrapped(HirExprKind::MoveArg, 101, string),
                ],
                Type::void(),
            )),
            HirStmt {
                kind: HirStmtKind::Return {
                    value: Some(call_expr(
                        CallTarget::Env(EnvOp::Count),
                        vec![local_expr(100, arguments)],
                        Type::int(),
                    )),
                },
                span: sp(),
            },
        ],
    );
    let lowered = lower_module(&hir_module(vec![function])).expect("MIR lowers");
    let function = &lowered.functions[0];
    let args_local = local_named(function, "args");
    let value_local = local_named(function, "value");

    let (block, append_at, append_dest, append_args) = find_env_call(function, EnvOp::Append);
    assert_eq!(append_dest, None);
    assert_eq!(append_args.len(), 2);
    assert_eq!(append_args[0], Operand::Local(args_local));
    // The `take` operand is a fresh temporary moved from the
    // caller's binding, never the binding slot itself.
    let Operand::Local(take_temp) = append_args[1] else {
        panic!("take operand is a local: {:?}", append_args[1]);
    };
    assert_ne!(take_temp, value_local);
    assert_eq!(function.locals[take_temp.index()].name, "take_arg");

    let instructions = &function.blocks[block].instructions;
    assert!(matches!(
        instructions[append_at - 1].kind,
        InstructionKind::BorrowMut { arg_index: 0, local } if local == args_local
    ));
    assert!(matches!(
        instructions[append_at + 1].kind,
        InstructionKind::EndBorrow { arg_index: 0, local } if local == args_local
    ));
    assert!(
        instructions[..append_at].iter().any(|instruction| {
            matches!(
                &instruction.kind,
                InstructionKind::Move { dest, source }
                    if *dest == take_temp && *source == value_local
            )
        }),
        "the take temporary is moved from `value` before the call"
    );

    let (block, count_at, count_dest, count_args) = find_env_call(function, EnvOp::Count);
    let count_dest = count_dest.expect("count dest");
    assert_eq!(function.locals[count_dest.index()].ty, Type::int());
    assert_eq!(count_args, vec![Operand::Local(args_local)]);
    let instructions = &function.blocks[block].instructions;
    assert!(matches!(
        instructions[count_at - 1].kind,
        InstructionKind::Borrow { arg_index: 0, local } if local == args_local
    ));
    assert!(matches!(
        instructions[count_at + 1].kind,
        InstructionKind::EndBorrow { arg_index: 0, local } if local == args_local
    ));
}

#[test]
fn env_no_argument_and_scalar_slots_carry_no_extra_markers() {
    let arguments = Type::Arguments;
    // `args()` / `empty_args()`: destinations, no operands, and no
    // borrow markers anywhere in the function.
    let producers = hir_function(
        20,
        "producers",
        Vec::new(),
        Type::void(),
        vec![
            expr_stmt(call_expr(
                CallTarget::Env(EnvOp::EmptyArgs),
                Vec::new(),
                arguments,
            )),
            expr_stmt(call_expr(
                CallTarget::Env(EnvOp::Args),
                Vec::new(),
                Type::Enum(sym(999)),
            )),
        ],
    );
    let lowered = lower_module(&hir_module(vec![producers])).expect("MIR lowers");
    let function = &lowered.functions[0];
    let (_, _, empty_dest, empty_args) = find_env_call(function, EnvOp::EmptyArgs);
    assert_eq!(empty_args.len(), 0);
    assert_eq!(
        function.locals[empty_dest.expect("empty_args dest").index()].ty,
        arguments
    );
    let (_, _, args_dest, args_args) = find_env_call(function, EnvOp::Args);
    assert!(args_dest.is_some());
    assert_eq!(args_args.len(), 0);
    let marker_count = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter(|instruction| {
            matches!(
                instruction.kind,
                InstructionKind::Borrow { .. }
                    | InstructionKind::BorrowMut { .. }
                    | InstructionKind::EndBorrow { .. }
            )
        })
        .count();
    assert_eq!(marker_count, 0);

    // `at(args, index)`: a shared `Borrow` for slot 0 only; the
    // scalar index is snapshotted and unmarked, like any read.
    let at_fn = hir_function(
        21,
        "at_fn",
        vec![
            param(200, "args", ParamMode::Read, arguments),
            param(201, "index", ParamMode::Read, Type::int()),
        ],
        Type::void(),
        vec![expr_stmt(call_expr(
            CallTarget::Env(EnvOp::At),
            vec![local_expr(200, arguments), local_expr(201, Type::int())],
            Type::Enum(sym(998)),
        ))],
    );
    let lowered = lower_module(&hir_module(vec![at_fn])).expect("MIR lowers");
    let function = &lowered.functions[0];
    let args_local = local_named(function, "args");
    let index_local = local_named(function, "index");
    let (block, at_at, _, at_args) = find_env_call(function, EnvOp::At);
    assert_eq!(at_args.len(), 2);
    assert_eq!(at_args[0], Operand::Local(args_local));
    let Operand::Local(snapshot) = at_args[1] else {
        panic!("index operand is a local: {:?}", at_args[1]);
    };
    assert_ne!(snapshot, index_local);
    assert_eq!(function.locals[snapshot.index()].name, "snapshot");
    assert_eq!(function.locals[snapshot.index()].ty, Type::int());
    let instructions = &function.blocks[block].instructions;
    assert!(matches!(
        instructions[at_at - 1].kind,
        InstructionKind::Borrow { arg_index: 0, local } if local == args_local
    ));
    assert!(matches!(
        instructions[at_at + 1].kind,
        InstructionKind::EndBorrow { arg_index: 0, local } if local == args_local
    ));
}

#[test]
fn child_process_pump_and_predicate_take_the_ordinary_call_window() {
    // ADR-031: `pump(mut child, input, offset, timeout_ms)` gets
    // an exclusive `BorrowMut` window on slot 0 (the `Child`
    // handle) and a shared `Borrow` on the buffer slot 1, with no
    // markers for the scalar slots; the read-only `stdin_closed`
    // predicate takes a shared `Borrow` on the same child slot.
    let child = Type::Child;
    let buffer = Type::primitive(Primitive::Buffer);
    let function = hir_function(
        30,
        "pump_then_closed",
        vec![
            param(300, "child", ParamMode::Mut, child),
            param(301, "input", ParamMode::Read, buffer),
            param(302, "offset", ParamMode::Read, Type::int()),
            param(303, "timeout", ParamMode::Read, Type::int()),
        ],
        Type::void(),
        vec![
            expr_stmt(call_expr(
                CallTarget::Env(EnvOp::ProcessPump),
                vec![
                    wrapped(HirExprKind::MutArg, 300, child),
                    local_expr(301, buffer),
                    local_expr(302, Type::int()),
                    local_expr(303, Type::int()),
                ],
                Type::Enum(sym(999)),
            )),
            expr_stmt(call_expr(
                CallTarget::Env(EnvOp::ProcessStdinClosed),
                vec![local_expr(300, child)],
                Type::bool(),
            )),
        ],
    );
    let lowered = lower_module(&hir_module(vec![function])).expect("MIR lowers");
    let function = &lowered.functions[0];
    let child_local = local_named(function, "child");
    let input_local = local_named(function, "input");

    let (block, pump_at, _dest, pump_args) = find_env_call(function, EnvOp::ProcessPump);
    assert_eq!(pump_args.len(), 4);
    assert_eq!(pump_args[0], Operand::Local(child_local));
    assert_eq!(pump_args[1], Operand::Local(input_local));
    let instructions = &function.blocks[block].instructions;
    assert!(matches!(
        instructions[pump_at - 2].kind,
        InstructionKind::BorrowMut { arg_index: 0, local } if local == child_local
    ));
    assert!(matches!(
        instructions[pump_at - 1].kind,
        InstructionKind::Borrow { arg_index: 1, local } if local == input_local
    ));
    assert!(matches!(
        instructions[pump_at + 1].kind,
        InstructionKind::EndBorrow { arg_index: 1, local } if local == input_local
    ));
    assert!(matches!(
        instructions[pump_at + 2].kind,
        InstructionKind::EndBorrow { arg_index: 0, local } if local == child_local
    ));

    let (block, closed_at, dest, closed_args) = find_env_call(function, EnvOp::ProcessStdinClosed);
    assert_eq!(closed_args, vec![Operand::Local(child_local)]);
    assert_eq!(
        function.locals[dest.expect("stdin_closed dest").index()].ty,
        Type::bool()
    );
    let instructions = &function.blocks[block].instructions;
    assert!(matches!(
        instructions[closed_at - 1].kind,
        InstructionKind::Borrow { arg_index: 0, local } if local == child_local
    ));
    assert!(matches!(
        instructions[closed_at + 1].kind,
        InstructionKind::EndBorrow { arg_index: 0, local } if local == child_local
    ));
}

#[test]
fn env_descriptor_modes_and_signature_agree() {
    let cases: [(EnvOp, &[ParamMode], &[&str], &str); 5] = [
        (EnvOp::Args, &[], &[], "Result[Arguments, EnvError]"),
        (EnvOp::EmptyArgs, &[], &[], "Arguments"),
        (
            EnvOp::Append,
            &[ParamMode::Mut, ParamMode::Take],
            &["Arguments", "string"],
            "void",
        ),
        (EnvOp::Count, &[ParamMode::Read], &["Arguments"], "int"),
        (
            EnvOp::At,
            &[ParamMode::Read, ParamMode::Read],
            &["Arguments", "int"],
            "Option[string]",
        ),
    ];
    for (op, modes, params, result) in cases {
        assert_eq!(op.modes(), modes, "{op:?}");
        let signature = op.signature(sp());
        assert_eq!(signature.param_modes.as_slice(), modes, "{op:?}");
        assert_eq!(signature.params.len(), modes.len(), "{op:?}");
        assert_eq!(signature.param_names.len(), modes.len(), "{op:?}");
        let param_displays: Vec<String> = signature
            .params
            .iter()
            .map(|param| param.display_name())
            .collect();
        assert_eq!(
            param_displays,
            params
                .iter()
                .map(|param| (*param).to_owned())
                .collect::<Vec<_>>(),
            "{op:?}"
        );
        assert_eq!(signature.return_type.display_name(), result, "{op:?}");
        // `EnvOp` is Copy: the descriptor stays usable by value.
        let copied = op;
        assert_eq!(copied.modes(), modes, "{op:?}");
    }
}
