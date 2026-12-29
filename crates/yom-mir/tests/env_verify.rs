//! MIR forgery tests for the private `std.env` operations
//! (ADR-029, argument-bindings checkpoint): hand-built modules
//! exercising `verify_module_with_env` positively for all five
//! operations inside their granted wrappers, and negatively for
//! ungranted or wrong-wrapper targets, descriptor arity, nonlocal
//! and wrongly typed operands, mode and alias violations, reused
//! `take` flow, borrow-marker windows, missing or extra
//! destinations, owner swaps, and lookalike canonical enums
//! (wrong variants, tags, payloads, layouts or copyability).

use std::collections::HashMap;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, ConstValue, EnvGrants, Instruction, InstructionKind, LocalId, MirEnum,
    MirEnumField, MirFunction, MirLocal, MirModule, MirVariant, Operand, ParamMode, Terminator,
    TerminatorKind, VerifiedMir, verify_module, verify_module_with_env,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{EnvOp, Layout, Primitive, Type};

const MAIN: usize = 0;
const ENV_ERROR: usize = 10;
const ARGS_RESULT: usize = 11;
const STRING_OPTION: usize = 12;
const WRAPPER_ARGS: usize = 20;
const WRAPPER_EMPTY_ARGS: usize = 21;
const WRAPPER_APPEND: usize = 22;
const WRAPPER_COUNT: usize = 23;
const WRAPPER_AT: usize = 24;

fn sym(index: usize) -> SymbolId {
    SymbolId::from_index(index)
}

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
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

fn immutable_local(ty: Type) -> MirLocal {
    MirLocal {
        mutable: false,
        ..local(ty)
    }
}

fn borrowed_local(ty: Type) -> MirLocal {
    MirLocal {
        mutable: false,
        is_borrowed: true,
        ..local(ty)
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

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn borrow(arg_index: usize, local_index: usize) -> Instruction {
    instruction(InstructionKind::Borrow {
        arg_index,
        local: lid(local_index),
    })
}

fn borrow_mut(arg_index: usize, local_index: usize) -> Instruction {
    instruction(InstructionKind::BorrowMut {
        arg_index,
        local: lid(local_index),
    })
}

fn end_borrow(arg_index: usize, local_index: usize) -> Instruction {
    instruction(InstructionKind::EndBorrow {
        arg_index,
        local: lid(local_index),
    })
}

fn env_call(op: EnvOp, dest: Option<usize>, args: Vec<Operand>) -> Instruction {
    instruction(InstructionKind::Call {
        dest: dest.map(lid),
        target: CallTarget::Env(op),
        args,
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

fn ret(local_index: usize) -> TerminatorKind {
    TerminatorKind::Return {
        value: Some(Operand::Local(lid(local_index))),
    }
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
    }
}

fn module_with(enums: Vec<MirEnum>, functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        structs: Vec::new(),
        enums,
        functions,
        tests: Vec::new(),
    }
}

fn unit_variant(name: &str, discriminant: u32) -> MirVariant {
    MirVariant {
        name: name.to_owned(),
        discriminant,
        payload: Vec::new(),
    }
}

fn payload_variant(name: &str, discriminant: u32, ty: Type) -> MirVariant {
    MirVariant {
        name: name.to_owned(),
        discriminant,
        payload: vec![MirEnumField { ty, offset: 8 }],
    }
}

fn env_error_enum() -> MirEnum {
    MirEnum {
        symbol: sym(ENV_ERROR),
        name: "EnvError".to_owned(),
        variants: vec![
            unit_variant("InvalidName", 0),
            unit_variant("InvalidText", 1),
            unit_variant("Io", 2),
        ],
        copyable: true,
        payload_offset: 4,
        layout: Layout { size: 4, align: 4 },
    }
}

fn args_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(ARGS_RESULT),
        name: "Result[Arguments, EnvError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::Arguments),
            payload_variant("Err", 1, Type::Enum(sym(ENV_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn string_option_enum() -> MirEnum {
    MirEnum {
        symbol: sym(STRING_OPTION),
        name: "Option[string]".to_owned(),
        variants: vec![
            unit_variant("None", 0),
            payload_variant("Some", 1, Type::primitive(Primitive::String)),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

/// The canonical enums in fixed order: `EnvError`, the arguments
/// result, then the string option.
fn canonical_enums() -> Vec<MirEnum> {
    vec![env_error_enum(), args_result_enum(), string_option_enum()]
}

fn grants() -> EnvGrants {
    EnvGrants {
        wrappers: HashMap::from([
            (sym(WRAPPER_ARGS), EnvOp::Args),
            (sym(WRAPPER_EMPTY_ARGS), EnvOp::EmptyArgs),
            (sym(WRAPPER_APPEND), EnvOp::Append),
            (sym(WRAPPER_COUNT), EnvOp::Count),
            (sym(WRAPPER_AT), EnvOp::At),
        ]),
        env_error: sym(ENV_ERROR),
        args_result: sym(ARGS_RESULT),
        string_option: sym(STRING_OPTION),
    }
}

fn args_wrapper() -> MirFunction {
    function(
        "env_args",
        WRAPPER_ARGS,
        vec![],
        vec![local(Type::Enum(sym(ARGS_RESULT)))],
        vec![block(
            vec![env_call(EnvOp::Args, Some(0), vec![])],
            ret(0),
        )],
        Type::Enum(sym(ARGS_RESULT)),
    )
}

fn empty_args_wrapper() -> MirFunction {
    function(
        "env_empty_args",
        WRAPPER_EMPTY_ARGS,
        vec![],
        vec![local(Type::Arguments)],
        vec![block(
            vec![env_call(EnvOp::EmptyArgs, Some(0), vec![])],
            ret(0),
        )],
        Type::Arguments,
    )
}

fn append_wrapper() -> MirFunction {
    function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
            local(Type::Arguments),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
                // The mutated list stays live and usable after
                // the call; the take argument is consumed by it.
                instruction(InstructionKind::Clone {
                    dest: lid(2),
                    source: Operand::Local(lid(0)),
                }),
                instruction(InstructionKind::Drop { local: lid(2) }),
            ],
            ret_none(),
        )],
        Type::void(),
    )
}

fn count_wrapper() -> MirFunction {
    function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Count, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::int(),
    )
}

fn at_wrapper() -> MirFunction {
    function(
        "env_at",
        WRAPPER_AT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
            local(Type::Enum(sym(STRING_OPTION))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::At,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(STRING_OPTION)),
    )
}

fn all_wrappers_module() -> MirModule {
    module_with(
        canonical_enums(),
        vec![
            args_wrapper(),
            empty_args_wrapper(),
            append_wrapper(),
            count_wrapper(),
            at_wrapper(),
        ],
    )
}

fn check_invalid(result: Result<VerifiedMir, Vec<Diagnostic>>, needle: &str) {
    let diagnostics = result.expect_err("module should be rejected");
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

fn expect_invalid(module: &MirModule, needle: &str) {
    check_invalid(verify_module_with_env(module, &grants()), needle);
}

fn expect_invalid_default(module: &MirModule, needle: &str) {
    check_invalid(verify_module(module), needle);
}

#[test]
fn all_five_wrappers_verify_with_grants() {
    verify_module_with_env(&all_wrappers_module(), &grants())
        .expect("granted wrappers with canonical shapes should verify");
}

#[test]
fn env_call_without_grants_is_rejected() {
    expect_invalid_default(&all_wrappers_module(), "has no grant");
}

#[test]
fn ordinary_caller_of_granted_wrapper_verifies() {
    // Callers reach the operation only through the ordinary
    // wrapper signature: a `mut` list and a `take` string, with
    // the usual marker window and flow effects.
    let main = function(
        "main",
        MAIN,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Function(sym(WRAPPER_APPEND)),
                    args: vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                }),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![main, append_wrapper()]);
    verify_module_with_env(&module, &grants())
        .expect("ordinary call to the granted wrapper should verify");
}

#[test]
fn env_call_outside_wrapper_is_rejected() {
    // A perfectly shaped count call in `main` still has no
    // authority: only the granted wrapper may call the operation.
    let main = function(
        "main",
        MAIN,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Count, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![main]);
    expect_invalid(&module, "is not authorized");
}

#[test]
fn wrong_wrapper_for_operation_is_rejected() {
    // The append wrapper's symbol authorizes only append; a count
    // call inside it is a target substitution.
    let forged = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
            local(Type::int()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Count, Some(2), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "is not authorized");
}

#[test]
fn arity_forgeries_are_rejected() {
    let missing = function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
        ],
        vec![block(vec![env_call(EnvOp::Count, Some(1), vec![])], ret(1))],
        Type::int(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![missing]),
        "expects 1 argument",
    );

    let short_append = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(EnvOp::Append, None, vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![short_append]),
        "expects 2 argument",
    );
}

#[test]
fn nonlocal_handles_are_rejected() {
    let const_count = function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
        ],
        vec![block(
            vec![env_call(
                EnvOp::Count,
                Some(1),
                vec![Operand::Const(ConstValue::Int(0))],
            )],
            ret(1),
        )],
        Type::int(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![const_count]),
        "does not match expected type",
    );

    let const_append = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![env_call(
                EnvOp::Append,
                None,
                vec![
                    Operand::Const(ConstValue::Int(3)),
                    Operand::Local(lid(1)),
                ],
            )],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![const_append]),
        "is not a local",
    );
}

#[test]
fn destination_forgeries_are_rejected() {
    // Wrong destination type.
    let wrong_type = function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::primitive(Primitive::String)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Count, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![wrong_type]),
        "destination type",
    );

    // Missing destination on a non-void operation.
    let missing = function(
        "env_at",
        WRAPPER_AT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::At,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![missing]),
        "exactly one destination",
    );

    // A destination on the void operation.
    let extra = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
            local(Type::int()),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![extra]),
        "returns void but call has a destination",
    );
}

#[test]
fn mode_forgeries_are_rejected() {
    // An immutable list local cannot be the exclusive append target.
    let immutable_mut = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
            immutable_local(Type::Arguments),
        ],
        vec![block(
            vec![
                instruction(InstructionKind::Clone {
                    dest: lid(2),
                    source: Operand::Local(lid(0)),
                }),
                borrow_mut(0, 2),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(2)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 2),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![immutable_mut]),
        "cannot mutably borrow immutable local",
    );

    // A borrowed view cannot be the transferred string.
    let borrowed_take = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
            borrowed_local(Type::primitive(Primitive::String)),
        ],
        vec![block(
            vec![
                instruction(InstructionKind::MakeString {
                    dest: lid(2),
                    value: "forged".to_owned(),
                }),
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(2))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![borrowed_take]),
        "cannot move borrowed local",
    );
}

#[test]
fn same_local_conflict_is_rejected() {
    let forged = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![forged]),
        "conflicting arguments",
    );
}

#[test]
fn reused_take_is_rejected_by_flow() {
    // The first append consumes the string local; the second use
    // is a use after move.
    let forged = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![forged]),
        "use of moved-from local",
    );
}

#[test]
fn uninitialized_operand_is_rejected() {
    let forged = function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
            local(Type::Arguments),
        ],
        vec![block(
            vec![
                borrow(0, 2),
                env_call(EnvOp::Count, Some(1), vec![Operand::Local(lid(2))]),
                end_borrow(0, 2),
            ],
            ret(1),
        )],
        Type::int(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![forged]),
        "use of uninitialized local",
    );
}

#[test]
fn marker_forgeries_are_rejected() {
    // Missing markers before a shared-borrow call.
    let unmarked = function(
        "env_count",
        WRAPPER_COUNT,
        vec![lid(0)],
        vec![
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::int()),
        ],
        vec![block(
            vec![env_call(EnvOp::Count, Some(1), vec![Operand::Local(lid(0))])],
            ret(1),
        )],
        Type::int(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![unmarked]),
        "missing borrow markers",
    );

    // A shared Borrow where the exclusive window requires BorrowMut.
    let wrong_kind = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::Arguments, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![wrong_kind]),
        "do not match the callee signature",
    );
}

#[test]
fn lookalike_result_payload_is_rejected() {
    // The granted symbol is right but its definition is not the
    // canonical Result[Arguments, EnvError]: Err carries an int.
    let mut enums = canonical_enums();
    enums[1].variants[1].payload[0].ty = Type::int();
    let module = module_with(enums, vec![args_wrapper()]);
    expect_invalid(&module, "variant `Err` field 0");
}

#[test]
fn wrong_option_tag_is_rejected() {
    let mut enums = canonical_enums();
    enums[2].variants[1].discriminant = 7;
    let module = module_with(enums, vec![at_wrapper()]);
    expect_invalid(&module, "discriminant 7, expected 1");
}

#[test]
fn extra_env_error_variant_is_rejected() {
    let mut enums = canonical_enums();
    enums[0].variants.push(unit_variant("Bogus", 3));
    let module = module_with(enums, vec![args_wrapper()]);
    expect_invalid(&module, "has 4 variant(s), expected 3");
}

#[test]
fn wrong_option_layout_is_rejected() {
    let mut enums = canonical_enums();
    enums[2].layout.size = 8;
    let module = module_with(enums, vec![at_wrapper()]);
    expect_invalid(&module, "env grant `Option[string]` layout size 8");
}

#[test]
fn wrong_option_copyable_is_rejected() {
    let mut enums = canonical_enums();
    enums[2].copyable = true;
    let module = module_with(enums, vec![at_wrapper()]);
    expect_invalid(&module, "copyable true does not match expected false");
}

#[test]
fn missing_granted_enum_is_rejected() {
    let enums = vec![env_error_enum(), args_result_enum()];
    let module = module_with(enums, vec![at_wrapper()]);
    expect_invalid(&module, "is not present in the module enums");
}

#[test]
fn owner_swap_is_rejected() {
    // ProcessOutput is a different sealed kind: it never
    // satisfies the append wrapper's Arguments parameter.
    let forged = function(
        "env_append",
        WRAPPER_APPEND,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::ProcessOutput, ParamMode::Mut),
            param_local(Type::primitive(Primitive::String), ParamMode::Take),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");
}
