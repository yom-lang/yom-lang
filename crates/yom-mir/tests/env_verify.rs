//! MIR forgery tests for the private `std.env`/`std.fs`
//! operations (ADR-029, argument-bindings checkpoint and the
//! P5.11/P5.13 production integration): hand-built modules
//! exercising `verify_module_with_env` positively for all eight
//! operations inside their granted wrappers, and negatively for
//! ungranted or wrong-wrapper targets, descriptor arity, nonlocal
//! and wrongly typed operands, mode and alias violations, reused
//! `take` flow, borrow-marker windows, missing or extra
//! destinations, owner swaps, and lookalike canonical enums
//! (wrong variants, tags, payloads, layouts or copyability),
//! including the nested `Result[Option[string], EnvError]` shape
//! of `get` and the unit-`Ok` `Result[void, FileError]` shape of
//! `write_text`.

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
use yom_types::{CanonicalType, EnvOp, Layout, OsEnum, Primitive, Type};

const MAIN: usize = 0;
const ENV_ERROR: usize = 10;
const ARGS_RESULT: usize = 11;
const STRING_OPTION: usize = 12;
const FILE_ERROR: usize = 13;
const GET_RESULT: usize = 14;
const READ_TEXT_RESULT: usize = 15;
const WRITE_TEXT_RESULT: usize = 16;
const WRAPPER_ARGS: usize = 20;
const WRAPPER_EMPTY_ARGS: usize = 21;
const WRAPPER_APPEND: usize = 22;
const WRAPPER_COUNT: usize = 23;
const WRAPPER_AT: usize = 24;
const WRAPPER_GET: usize = 25;
const WRAPPER_READ_TEXT: usize = 26;
const WRAPPER_WRITE_TEXT: usize = 27;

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

fn file_error_enum() -> MirEnum {
    MirEnum {
        symbol: sym(FILE_ERROR),
        name: "FileError".to_owned(),
        variants: vec![
            unit_variant("InvalidPath", 0),
            unit_variant("NotFound", 1),
            unit_variant("PermissionDenied", 2),
            unit_variant("InvalidText", 3),
            unit_variant("TooLarge", 4),
            unit_variant("Io", 5),
        ],
        copyable: true,
        payload_offset: 4,
        layout: Layout { size: 4, align: 4 },
    }
}

fn get_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(GET_RESULT),
        name: "Result[Option[string], EnvError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::Enum(sym(STRING_OPTION))),
            payload_variant("Err", 1, Type::Enum(sym(ENV_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn read_text_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(READ_TEXT_RESULT),
        name: "Result[string, FileError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::primitive(Primitive::String)),
            payload_variant("Err", 1, Type::Enum(sym(FILE_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn write_text_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(WRITE_TEXT_RESULT),
        name: "Result[void, FileError]".to_owned(),
        variants: vec![
            unit_variant("Ok", 0),
            payload_variant("Err", 1, Type::Enum(sym(FILE_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

/// The canonical enums in fixed order: `EnvError`, the arguments
/// result, the string option, then `FileError` and the
/// `get`/`read_text`/`write_text` results.
fn canonical_enums() -> Vec<MirEnum> {
    vec![
        env_error_enum(),
        args_result_enum(),
        string_option_enum(),
        file_error_enum(),
        get_result_enum(),
        read_text_result_enum(),
        write_text_result_enum(),
    ]
}

fn string_key() -> CanonicalType {
    CanonicalType::Primitive(Primitive::String)
}

fn env_error_key() -> CanonicalType {
    CanonicalType::Os(OsEnum::EnvError)
}

fn file_error_key() -> CanonicalType {
    CanonicalType::Os(OsEnum::FileError)
}

fn string_option_key() -> CanonicalType {
    CanonicalType::Option(Box::new(string_key()))
}

fn args_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::Arguments),
        Box::new(env_error_key()),
    )
}

fn get_result_key() -> CanonicalType {
    CanonicalType::Result(Box::new(string_option_key()), Box::new(env_error_key()))
}

fn read_text_result_key() -> CanonicalType {
    CanonicalType::Result(Box::new(string_key()), Box::new(file_error_key()))
}

fn write_text_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::Void)),
        Box::new(file_error_key()),
    )
}

fn grants() -> EnvGrants {
    EnvGrants {
        wrappers: HashMap::from([
            (sym(WRAPPER_ARGS), EnvOp::Args),
            (sym(WRAPPER_EMPTY_ARGS), EnvOp::EmptyArgs),
            (sym(WRAPPER_APPEND), EnvOp::Append),
            (sym(WRAPPER_COUNT), EnvOp::Count),
            (sym(WRAPPER_AT), EnvOp::At),
            (sym(WRAPPER_GET), EnvOp::Get),
            (sym(WRAPPER_READ_TEXT), EnvOp::ReadText),
            (sym(WRAPPER_WRITE_TEXT), EnvOp::WriteText),
        ]),
        enums: HashMap::from([
            (env_error_key(), sym(ENV_ERROR)),
            (file_error_key(), sym(FILE_ERROR)),
            (string_option_key(), sym(STRING_OPTION)),
            (args_result_key(), sym(ARGS_RESULT)),
            (get_result_key(), sym(GET_RESULT)),
            (read_text_result_key(), sym(READ_TEXT_RESULT)),
            (write_text_result_key(), sym(WRITE_TEXT_RESULT)),
        ]),
    }
}

fn grants_without(canonical: &CanonicalType) -> EnvGrants {
    let mut granted = grants();
    granted.enums.remove(canonical);
    granted
}

fn args_wrapper() -> MirFunction {
    function(
        "env_args",
        WRAPPER_ARGS,
        vec![],
        vec![local(Type::Enum(sym(ARGS_RESULT)))],
        vec![block(vec![env_call(EnvOp::Args, Some(0), vec![])], ret(0))],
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

fn get_wrapper() -> MirFunction {
    function(
        "env_get",
        WRAPPER_GET,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(GET_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Get, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(GET_RESULT)),
    )
}

fn read_text_wrapper() -> MirFunction {
    function(
        "fs_read_text",
        WRAPPER_READ_TEXT,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(READ_TEXT_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ReadText, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(READ_TEXT_RESULT)),
    )
}

fn write_text_wrapper() -> MirFunction {
    function(
        "fs_write_text",
        WRAPPER_WRITE_TEXT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(WRITE_TEXT_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::WriteText,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(WRITE_TEXT_RESULT)),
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
            get_wrapper(),
            read_text_wrapper(),
            write_text_wrapper(),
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

fn expect_invalid_with(module: &MirModule, granted: &EnvGrants, needle: &str) {
    check_invalid(verify_module_with_env(module, granted), needle);
}

fn expect_invalid_default(module: &MirModule, needle: &str) {
    check_invalid(verify_module(module), needle);
}

#[test]
fn all_eight_wrappers_verify_with_grants() {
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
    for wrapper in all_wrappers_module().functions {
        let arity = wrapper.params.len();
        for actual in (0..=arity + 1).filter(|n| *n != arity) {
            let mut forged = wrapper.clone();
            let args = forged.blocks[0]
                .instructions
                .iter_mut()
                .find_map(|instruction| match &mut instruction.kind {
                    InstructionKind::Call { args, .. } => Some(args),
                    _ => None,
                })
                .unwrap();
            args.resize(actual, Operand::Const(ConstValue::Int(0)));
            expect_invalid(
                &module_with(canonical_enums(), vec![forged]),
                &format!("expects {arity} argument"),
            );
        }
    }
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
                vec![Operand::Const(ConstValue::Int(3)), Operand::Local(lid(1))],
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
            vec![env_call(
                EnvOp::Count,
                Some(1),
                vec![Operand::Local(lid(0))],
            )],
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
fn swapped_variant_payloads_are_rejected() {
    for (index, wrapper, needle) in [
        (1, args_wrapper(), "variant `Ok` field 0"),
        (2, at_wrapper(), "variant `None` has 1 payload field"),
    ] {
        let mut enums = canonical_enums();
        let (first, second) = enums[index].variants.split_at_mut(1);
        std::mem::swap(&mut first[0].payload, &mut second[0].payload);
        expect_invalid(&module_with(enums, vec![wrapper]), needle);
    }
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
    for mut forged in [append_wrapper(), count_wrapper(), at_wrapper()] {
        forged.locals[0].ty = Type::ProcessOutput;
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "signature does not match");
    }
    let mut enums = canonical_enums();
    enums[1].variants[0].payload[0].ty = Type::ProcessOutput;
    expect_invalid(
        &module_with(enums, vec![args_wrapper()]),
        "variant `Ok` field 0",
    );
    let mut empty = empty_args_wrapper();
    empty.locals[0].ty = Type::ProcessOutput;
    expect_invalid(
        &module_with(canonical_enums(), vec![empty]),
        "destination type",
    );
}

#[test]
fn new_op_in_wrong_wrapper_is_rejected() {
    // The read-text wrapper's symbol authorizes only read-text; a
    // perfectly shaped get call inside it is a substitution.
    let forged = function(
        "fs_read_text",
        WRAPPER_READ_TEXT,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(GET_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Get, Some(1), vec![Operand::Local(lid(0))]),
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
fn new_op_destination_forgeries_are_rejected() {
    // Missing destination on the non-void get operation.
    let missing_get = function(
        "env_get",
        WRAPPER_GET,
        vec![lid(0)],
        vec![param_local(
            Type::primitive(Primitive::String),
            ParamMode::Read,
        )],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::Get, None, vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![missing_get]),
        "requires exactly one destination",
    );

    // Missing destination on write-text, whose unit success still
    // travels inside a `Result[void, FileError]` destination.
    let missing_write = function(
        "fs_write_text",
        WRAPPER_WRITE_TEXT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::WriteText,
                    None,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![missing_write]),
        "requires exactly one destination",
    );

    // Wrong destination type on write-text.
    let wrong_write = function(
        "fs_write_text",
        WRAPPER_WRITE_TEXT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::primitive(Primitive::String)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::WriteText,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![wrong_write]),
        "destination type",
    );
}

#[test]
fn write_text_missing_borrow_markers_are_rejected() {
    // Both read-string arguments need shared-borrow markers; a
    // bare two-argument call has neither.
    let unmarked = function(
        "fs_write_text",
        WRAPPER_WRITE_TEXT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(WRITE_TEXT_RESULT))),
        ],
        vec![block(
            vec![env_call(
                EnvOp::WriteText,
                Some(2),
                vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
            )],
            ret(2),
        )],
        Type::Enum(sym(WRITE_TEXT_RESULT)),
    );
    expect_invalid(
        &module_with(canonical_enums(), vec![unmarked]),
        "missing borrow markers",
    );
}

#[test]
fn nested_option_shape_forgeries_are_rejected() {
    // Flattened success: `Ok` carries the string directly instead
    // of the nested `Option[string]` enum.
    let mut enums = canonical_enums();
    enums[4].variants[0].payload[0].ty = Type::primitive(Primitive::String);
    expect_invalid(
        &module_with(enums, vec![get_wrapper()]),
        "variant `Ok` field 0",
    );

    // Wrong nested enum identity: `Ok` carries the arguments
    // result instead of `Option[string]`.
    let mut enums = canonical_enums();
    enums[4].variants[0].payload[0].ty = Type::Enum(sym(ARGS_RESULT));
    expect_invalid(
        &module_with(enums, vec![get_wrapper()]),
        "variant `Ok` field 0",
    );
}

#[test]
fn void_success_shape_forgeries_are_rejected() {
    // The unit `Ok` of `Result[void, FileError]` gains a payload.
    let mut enums = canonical_enums();
    enums[6].variants[0] = payload_variant("Ok", 0, Type::primitive(Primitive::String));
    expect_invalid(
        &module_with(enums, vec![write_text_wrapper()]),
        "variant `Ok` has 1 payload field",
    );

    // Wrong physical layout for the unit-success result.
    let mut enums = canonical_enums();
    enums[6].layout.size = 8;
    expect_invalid(
        &module_with(enums, vec![write_text_wrapper()]),
        "env grant `Result[void, FileError]` layout size 8",
    );

    // The unit-success result is Copy (unit `Ok`, Copy `FileError`
    // in `Err`); claiming otherwise is a shape forgery.
    let mut enums = canonical_enums();
    enums[6].copyable = false;
    expect_invalid(
        &module_with(enums, vec![write_text_wrapper()]),
        "copyable false does not match expected true",
    );
}

#[test]
fn file_error_shape_forgeries_are_rejected() {
    let mut enums = canonical_enums();
    enums[3].variants[3].name = "Bogus".to_owned();
    expect_invalid(
        &module_with(enums, vec![read_text_wrapper()]),
        "variant 3 is named `Bogus`, expected `InvalidText`",
    );

    let mut enums = canonical_enums();
    enums[3].variants.push(unit_variant("Bogus", 6));
    expect_invalid(
        &module_with(enums, vec![read_text_wrapper()]),
        "has 7 variant(s), expected 6",
    );
}

#[test]
fn read_text_wrong_error_enum_is_rejected() {
    // `Err` carries `EnvError` instead of the canonical
    // `FileError` identity.
    let mut enums = canonical_enums();
    enums[5].variants[1].payload[0].ty = Type::Enum(sym(ENV_ERROR));
    expect_invalid(
        &module_with(enums, vec![read_text_wrapper()]),
        "variant `Err` field 0",
    );
}

#[test]
fn unrelated_granted_enum_is_rejected() {
    let mut extra = grants();
    extra.enums.insert(CanonicalType::InputError, sym(77));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![args_wrapper()]),
        &extra,
        "is not present in the module enums",
    );
}

#[test]
fn missing_grant_for_new_op_is_rejected() {
    // The nested `Option[string]` grant is absent, so the get
    // result cannot be named at its exact shape.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![get_wrapper()]),
        &grants_without(&string_option_key()),
        "canonical type is missing from the granted enums",
    );

    // The file-error grant is absent for write-text.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![write_text_wrapper()]),
        &grants_without(&file_error_key()),
        "canonical type is missing from the granted enums",
    );

    // The get result grant itself is absent.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![get_wrapper()]),
        &grants_without(&get_result_key()),
        "Result[Option[string], EnvError]` canonical type is missing",
    );
}

#[test]
fn grant_symbol_collision_is_rejected() {
    // Two distinct canonical types granted one symbol: the
    // env-error identity and the arguments-result specialization
    // may not alias.
    let mut collided = grants();
    let _ = collided.enums.insert(env_error_key(), sym(ARGS_RESULT));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![args_wrapper()]),
        &collided,
        "env grant symbol collision",
    );
}

#[test]
fn new_op_owner_swap_is_rejected() {
    for mut forged in [get_wrapper(), read_text_wrapper(), write_text_wrapper()] {
        forged.locals[0].ty = Type::ProcessOutput;
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "signature does not match");
    }
}
