//! MIR forgery tests for the private `std.env`/`std.fs`/
//! `std.json`/`std.process` operations (ADR-029, argument-bindings
//! checkpoint, the P5.11/P5.13 production integration, the P5.15
//! production JSON integration of ADR-030/D-A4-3, the
//! production process integration of ADR-029/process-host.md and
//! the interactive child operations of ADR-031):
//! hand-built modules exercising `verify_module_with_env`
//! positively for all thirty-two operations inside their granted
//! wrappers, and negatively for
//! ungranted or wrong-wrapper targets, descriptor arity, nonlocal
//! and wrongly typed operands, mode and alias violations, reused
//! `take` flow, borrow-marker windows, missing or extra
//! destinations, owner swaps, and lookalike canonical enums
//! (wrong variants, tags, payloads, layouts or copyability),
//! including the nested `Result[Option[string], EnvError]` shape
//! of `get`, the unit-`Ok` `Result[void, FileError]` shape of
//! `write_text`, the JSON shapes (`JsonError` with its
//! `int`-payload and unit variants, `Option[JsonValue]` nested
//! inside `Result[Option[JsonValue], JsonError]`, and the sealed
//! non-Copy `JsonValue` payloads), the process shapes
//! (`ProcessError` unit tags, `Termination` with its `int`
//! payloads, and the sealed non-Copy `ProcessOutput` payload of
//! `Result[ProcessOutput, ProcessError]`), and the ADR-031 child
//! shapes (the sealed non-Copy `Child` payload of
//! `Result[Child, ProcessError]`, `Result[int, ProcessError]`,
//! the unit-`Ok` `Result[void, ProcessError]`, and
//! `Result[Termination, ProcessError]`).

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
const JSON_ERROR: usize = 30;
const PARSE_RESULT: usize = 31;
const JSON_OPTION: usize = 32;
const JSON_FIELD_RESULT: usize = 33;
const AS_STRING_RESULT: usize = 34;
const AS_INT_RESULT: usize = 35;
const AS_BOOL_RESULT: usize = 36;
const WRAPPER_JSON_PARSE: usize = 40;
const WRAPPER_JSON_SERIALIZE: usize = 41;
const WRAPPER_JSON_FIELD: usize = 42;
const WRAPPER_JSON_AT: usize = 43;
const WRAPPER_JSON_AS_STRING: usize = 44;
const WRAPPER_JSON_AS_INT: usize = 45;
const WRAPPER_JSON_AS_BOOL: usize = 46;
const WRAPPER_JSON_IS_NULL: usize = 47;
const PROCESS_ERROR: usize = 50;
const RUN_RESULT: usize = 51;
const TERMINATION: usize = 52;
const WRAPPER_PROCESS_RUN: usize = 60;
const WRAPPER_PROCESS_STDOUT: usize = 61;
const WRAPPER_PROCESS_STDERR: usize = 62;
const WRAPPER_PROCESS_STATUS: usize = 63;
const WRAPPER_PROCESS_RUN_WITH_LIMIT: usize = 64;
const WRAPPER_PROCESS_RUN_STREAMED: usize = 65;
const SPAWN_RESULT: usize = 53;
const PUMP_RESULT: usize = 54;
const CLOSE_STDIN_RESULT: usize = 55;
const FINISH_RESULT: usize = 56;
const WRAPPER_PROCESS_SPAWN: usize = 66;
const WRAPPER_PROCESS_PUMP: usize = 67;
const WRAPPER_PROCESS_STDOUT_CHUNK: usize = 68;
const WRAPPER_PROCESS_STDERR_CHUNK: usize = 69;
const WRAPPER_PROCESS_CLOSE_STDIN: usize = 70;
const WRAPPER_PROCESS_EXITED: usize = 71;
const WRAPPER_PROCESS_DONE: usize = 72;
const WRAPPER_PROCESS_FINISH: usize = 73;
const WRAPPER_PROCESS_CANCEL: usize = 74;
const WRAPPER_PROCESS_STDIN_CLOSED: usize = 75;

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
        lexical_mut_loops: Vec::new(),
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

fn json_error_enum() -> MirEnum {
    // ADR-030/D-A4-3: tags 0-5 carry an `int` byte-offset payload at
    // offset 8, tags 6-8 are unit; u32 tag at offset 0, size 16,
    // alignment 8, Copy.
    MirEnum {
        symbol: sym(JSON_ERROR),
        name: "JsonError".to_owned(),
        variants: vec![
            payload_variant("InvalidSyntax", 0, Type::int()),
            payload_variant("TrailingData", 1, Type::int()),
            payload_variant("DuplicateKey", 2, Type::int()),
            payload_variant("InvalidUnicode", 3, Type::int()),
            payload_variant("LimitExceeded", 4, Type::int()),
            payload_variant("InvalidText", 5, Type::int()),
            unit_variant("WrongKind", 6),
            unit_variant("NotInteger", 7),
            unit_variant("OutOfRange", 8),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn parse_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(PARSE_RESULT),
        name: "Result[JsonValue, JsonError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::JsonValue),
            payload_variant("Err", 1, Type::Enum(sym(JSON_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn json_option_enum() -> MirEnum {
    MirEnum {
        symbol: sym(JSON_OPTION),
        name: "Option[JsonValue]".to_owned(),
        variants: vec![
            unit_variant("None", 0),
            payload_variant("Some", 1, Type::JsonValue),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn json_field_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(JSON_FIELD_RESULT),
        name: "Result[Option[JsonValue], JsonError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::Enum(sym(JSON_OPTION))),
            payload_variant("Err", 1, Type::Enum(sym(JSON_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn as_string_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(AS_STRING_RESULT),
        name: "Result[string, JsonError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::primitive(Primitive::String)),
            payload_variant("Err", 1, Type::Enum(sym(JSON_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn as_int_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(AS_INT_RESULT),
        name: "Result[int, JsonError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::int()),
            payload_variant("Err", 1, Type::Enum(sym(JSON_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn as_bool_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(AS_BOOL_RESULT),
        name: "Result[bool, JsonError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::bool()),
            payload_variant("Err", 1, Type::Enum(sym(JSON_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn process_error_enum() -> MirEnum {
    // ADR-029/process-host: five unit variants in tag order;
    // u32 tag at offset 0, size 4, alignment 4, Copy.
    MirEnum {
        symbol: sym(PROCESS_ERROR),
        name: "ProcessError".to_owned(),
        variants: vec![
            unit_variant("InvalidPath", 0),
            unit_variant("InvalidArgument", 1),
            unit_variant("Launch", 2),
            unit_variant("Capture", 3),
            unit_variant("Wait", 4),
        ],
        copyable: true,
        payload_offset: 4,
        layout: Layout { size: 4, align: 4 },
    }
}

fn termination_enum() -> MirEnum {
    // ADR-029/process-host: both variants carry one `int`
    // payload at offset 8; size 16, alignment 8, Copy.
    MirEnum {
        symbol: sym(TERMINATION),
        name: "Termination".to_owned(),
        variants: vec![
            payload_variant("Exited", 0, Type::int()),
            payload_variant("Signaled", 1, Type::int()),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn run_result_enum() -> MirEnum {
    MirEnum {
        symbol: sym(RUN_RESULT),
        name: "Result[ProcessOutput, ProcessError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::ProcessOutput),
            payload_variant("Err", 1, Type::Enum(sym(PROCESS_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn spawn_result_enum() -> MirEnum {
    // ADR-031: the sealed `Child` handle is a non-Copy `Ok`
    // payload; u32 tag, payloads at offset 8, size 16, align 8.
    MirEnum {
        symbol: sym(SPAWN_RESULT),
        name: "Result[Child, ProcessError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::Child),
            payload_variant("Err", 1, Type::Enum(sym(PROCESS_ERROR))),
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn pump_result_enum() -> MirEnum {
    // ADR-031: `int` success and `ProcessError` are both Copy, so
    // the pump result is Copy at the same 16/8 layout.
    MirEnum {
        symbol: sym(PUMP_RESULT),
        name: "Result[int, ProcessError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::int()),
            payload_variant("Err", 1, Type::Enum(sym(PROCESS_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn close_stdin_result_enum() -> MirEnum {
    // ADR-031: the unit-`Ok` form (no success payload), Copy.
    MirEnum {
        symbol: sym(CLOSE_STDIN_RESULT),
        name: "Result[void, ProcessError]".to_owned(),
        variants: vec![
            unit_variant("Ok", 0),
            payload_variant("Err", 1, Type::Enum(sym(PROCESS_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn finish_result_enum() -> MirEnum {
    // ADR-031: `Termination` and `ProcessError` are both Copy
    // enums occupying handle slots, so the result is Copy.
    MirEnum {
        symbol: sym(FINISH_RESULT),
        name: "Result[Termination, ProcessError]".to_owned(),
        variants: vec![
            payload_variant("Ok", 0, Type::Enum(sym(TERMINATION))),
            payload_variant("Err", 1, Type::Enum(sym(PROCESS_ERROR))),
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

/// The canonical enums in fixed order: `EnvError`, the arguments
/// result, the string option, then `FileError` and the
/// `get`/`read_text`/`write_text` results, followed by the JSON
/// enums (`JsonError`, the parse result, the JSON option, the
/// field/at result and the `as_*` results) at indices 7-13, the
/// process enums (`ProcessError`, `Termination` and the run
/// result) at indices 14-16, then the ADR-031 child results
/// (spawn, pump, close-stdin and finish/cancel) at 17-20.
fn canonical_enums() -> Vec<MirEnum> {
    vec![
        env_error_enum(),
        args_result_enum(),
        string_option_enum(),
        file_error_enum(),
        get_result_enum(),
        read_text_result_enum(),
        write_text_result_enum(),
        json_error_enum(),
        parse_result_enum(),
        json_option_enum(),
        json_field_result_enum(),
        as_string_result_enum(),
        as_int_result_enum(),
        as_bool_result_enum(),
        process_error_enum(),
        termination_enum(),
        run_result_enum(),
        spawn_result_enum(),
        pump_result_enum(),
        close_stdin_result_enum(),
        finish_result_enum(),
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

fn json_error_key() -> CanonicalType {
    CanonicalType::JsonError
}

fn json_value_key() -> CanonicalType {
    CanonicalType::JsonValue
}

fn json_option_key() -> CanonicalType {
    CanonicalType::Option(Box::new(json_value_key()))
}

fn json_result_key(success: CanonicalType) -> CanonicalType {
    CanonicalType::Result(Box::new(success), Box::new(json_error_key()))
}

fn parse_result_key() -> CanonicalType {
    json_result_key(json_value_key())
}

fn json_field_result_key() -> CanonicalType {
    json_result_key(json_option_key())
}

fn as_string_result_key() -> CanonicalType {
    json_result_key(string_key())
}

fn as_int_result_key() -> CanonicalType {
    json_result_key(CanonicalType::Primitive(Primitive::Int))
}

fn as_bool_result_key() -> CanonicalType {
    json_result_key(CanonicalType::Primitive(Primitive::Bool))
}

fn process_error_key() -> CanonicalType {
    CanonicalType::Os(OsEnum::ProcessError)
}

fn termination_key() -> CanonicalType {
    CanonicalType::Os(OsEnum::Termination)
}

fn run_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::ProcessOutput),
        Box::new(process_error_key()),
    )
}

fn spawn_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::Child),
        Box::new(process_error_key()),
    )
}

fn pump_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::Int)),
        Box::new(process_error_key()),
    )
}

fn close_stdin_result_key() -> CanonicalType {
    CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::Void)),
        Box::new(process_error_key()),
    )
}

fn finish_result_key() -> CanonicalType {
    CanonicalType::Result(Box::new(termination_key()), Box::new(process_error_key()))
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
            (sym(WRAPPER_JSON_PARSE), EnvOp::JsonParse),
            (sym(WRAPPER_JSON_SERIALIZE), EnvOp::JsonSerialize),
            (sym(WRAPPER_JSON_FIELD), EnvOp::JsonField),
            (sym(WRAPPER_JSON_AT), EnvOp::JsonAt),
            (sym(WRAPPER_JSON_AS_STRING), EnvOp::JsonAsString),
            (sym(WRAPPER_JSON_AS_INT), EnvOp::JsonAsInt),
            (sym(WRAPPER_JSON_AS_BOOL), EnvOp::JsonAsBool),
            (sym(WRAPPER_JSON_IS_NULL), EnvOp::JsonIsNull),
            (sym(WRAPPER_PROCESS_RUN), EnvOp::ProcessRun),
            (sym(WRAPPER_PROCESS_STDOUT), EnvOp::ProcessStdout),
            (sym(WRAPPER_PROCESS_STDERR), EnvOp::ProcessStderr),
            (sym(WRAPPER_PROCESS_STATUS), EnvOp::ProcessStatus),
            (
                sym(WRAPPER_PROCESS_RUN_WITH_LIMIT),
                EnvOp::ProcessRunWithLimit,
            ),
            (sym(WRAPPER_PROCESS_RUN_STREAMED), EnvOp::ProcessRunStreamed),
            (sym(WRAPPER_PROCESS_SPAWN), EnvOp::ProcessSpawn),
            (sym(WRAPPER_PROCESS_PUMP), EnvOp::ProcessPump),
            (sym(WRAPPER_PROCESS_STDOUT_CHUNK), EnvOp::ProcessStdoutChunk),
            (sym(WRAPPER_PROCESS_STDERR_CHUNK), EnvOp::ProcessStderrChunk),
            (sym(WRAPPER_PROCESS_CLOSE_STDIN), EnvOp::ProcessCloseStdin),
            (sym(WRAPPER_PROCESS_EXITED), EnvOp::ProcessExited),
            (sym(WRAPPER_PROCESS_DONE), EnvOp::ProcessDone),
            (sym(WRAPPER_PROCESS_FINISH), EnvOp::ProcessFinish),
            (sym(WRAPPER_PROCESS_CANCEL), EnvOp::ProcessCancel),
            (sym(WRAPPER_PROCESS_STDIN_CLOSED), EnvOp::ProcessStdinClosed),
        ]),
        enums: HashMap::from([
            (env_error_key(), sym(ENV_ERROR)),
            (file_error_key(), sym(FILE_ERROR)),
            (string_option_key(), sym(STRING_OPTION)),
            (args_result_key(), sym(ARGS_RESULT)),
            (get_result_key(), sym(GET_RESULT)),
            (read_text_result_key(), sym(READ_TEXT_RESULT)),
            (write_text_result_key(), sym(WRITE_TEXT_RESULT)),
            (json_error_key(), sym(JSON_ERROR)),
            (parse_result_key(), sym(PARSE_RESULT)),
            (json_option_key(), sym(JSON_OPTION)),
            (json_field_result_key(), sym(JSON_FIELD_RESULT)),
            (as_string_result_key(), sym(AS_STRING_RESULT)),
            (as_int_result_key(), sym(AS_INT_RESULT)),
            (as_bool_result_key(), sym(AS_BOOL_RESULT)),
            (process_error_key(), sym(PROCESS_ERROR)),
            (termination_key(), sym(TERMINATION)),
            (run_result_key(), sym(RUN_RESULT)),
            (spawn_result_key(), sym(SPAWN_RESULT)),
            (pump_result_key(), sym(PUMP_RESULT)),
            (close_stdin_result_key(), sym(CLOSE_STDIN_RESULT)),
            (finish_result_key(), sym(FINISH_RESULT)),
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

fn json_parse_wrapper() -> MirFunction {
    function(
        "json_parse",
        WRAPPER_JSON_PARSE,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(PARSE_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonParse, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(PARSE_RESULT)),
    )
}

fn json_serialize_wrapper() -> MirFunction {
    function(
        "json_serialize",
        WRAPPER_JSON_SERIALIZE,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::primitive(Primitive::String)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonSerialize, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::primitive(Primitive::String),
    )
}

fn json_field_wrapper() -> MirFunction {
    function(
        "json_field",
        WRAPPER_JSON_FIELD,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(JSON_FIELD_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::JsonField,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(JSON_FIELD_RESULT)),
    )
}

fn json_at_wrapper() -> MirFunction {
    function(
        "json_at",
        WRAPPER_JSON_AT,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
            local(Type::Enum(sym(JSON_FIELD_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::JsonAt,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(JSON_FIELD_RESULT)),
    )
}

fn json_as_string_wrapper() -> MirFunction {
    function(
        "json_as_string",
        WRAPPER_JSON_AS_STRING,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::Enum(sym(AS_STRING_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonAsString, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(AS_STRING_RESULT)),
    )
}

fn json_as_int_wrapper() -> MirFunction {
    function(
        "json_as_int",
        WRAPPER_JSON_AS_INT,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::Enum(sym(AS_INT_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonAsInt, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(AS_INT_RESULT)),
    )
}

fn json_as_bool_wrapper() -> MirFunction {
    function(
        "json_as_bool",
        WRAPPER_JSON_AS_BOOL,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::Enum(sym(AS_BOOL_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonAsBool, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(AS_BOOL_RESULT)),
    )
}

fn json_is_null_wrapper() -> MirFunction {
    function(
        "json_is_null",
        WRAPPER_JSON_IS_NULL,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonIsNull, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::bool(),
    )
}

fn process_run_wrapper() -> MirFunction {
    function(
        "process_run",
        WRAPPER_PROCESS_RUN,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::Enum(sym(RUN_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::ProcessRun,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(RUN_RESULT)),
    )
}

fn process_stdout_wrapper() -> MirFunction {
    function(
        "process_stdout",
        WRAPPER_PROCESS_STDOUT,
        vec![lid(0)],
        vec![
            param_local(Type::ProcessOutput, ParamMode::Read),
            local(Type::primitive(Primitive::Buffer)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessStdout, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::primitive(Primitive::Buffer),
    )
}

fn process_stderr_wrapper() -> MirFunction {
    function(
        "process_stderr",
        WRAPPER_PROCESS_STDERR,
        vec![lid(0)],
        vec![
            param_local(Type::ProcessOutput, ParamMode::Read),
            local(Type::primitive(Primitive::Buffer)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessStderr, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::primitive(Primitive::Buffer),
    )
}

fn process_status_wrapper() -> MirFunction {
    function(
        "process_status",
        WRAPPER_PROCESS_STATUS,
        vec![lid(0)],
        vec![
            param_local(Type::ProcessOutput, ParamMode::Read),
            local(Type::Enum(sym(TERMINATION))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessStatus, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(TERMINATION)),
    )
}

fn process_run_with_limit_wrapper() -> MirFunction {
    function(
        "process_run_with_limit",
        WRAPPER_PROCESS_RUN_WITH_LIMIT,
        vec![lid(0), lid(1), lid(2)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::Arguments, ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
            local(Type::Enum(sym(RUN_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::ProcessRunWithLimit,
                    Some(3),
                    vec![
                        Operand::Local(lid(0)),
                        Operand::Local(lid(1)),
                        Operand::Local(lid(2)),
                    ],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(3),
        )],
        Type::Enum(sym(RUN_RESULT)),
    )
}

fn process_run_streamed_wrapper() -> MirFunction {
    function(
        "process_run_streamed",
        WRAPPER_PROCESS_RUN_STREAMED,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::Enum(sym(RUN_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::ProcessRunStreamed,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(RUN_RESULT)),
    )
}

fn process_spawn_wrapper() -> MirFunction {
    function(
        "process_spawn",
        WRAPPER_PROCESS_SPAWN,
        vec![lid(0), lid(1)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            param_local(Type::Arguments, ParamMode::Read),
            local(Type::Enum(sym(SPAWN_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::ProcessSpawn,
                    Some(2),
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(2),
        )],
        Type::Enum(sym(SPAWN_RESULT)),
    )
}

fn process_pump_wrapper() -> MirFunction {
    // `pump(mut child, input, offset, timeout_ms)`: an exclusive
    // window on the child, a shared window on the buffer, and no
    // markers for the scalar offset/timeout arguments.
    function(
        "process_pump",
        WRAPPER_PROCESS_PUMP,
        vec![lid(0), lid(1), lid(2), lid(3)],
        vec![
            param_local(Type::Child, ParamMode::Mut),
            param_local(Type::primitive(Primitive::Buffer), ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
            param_local(Type::int(), ParamMode::Read),
            local(Type::Enum(sym(PUMP_RESULT))),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                borrow(1, 1),
                env_call(
                    EnvOp::ProcessPump,
                    Some(4),
                    vec![
                        Operand::Local(lid(0)),
                        Operand::Local(lid(1)),
                        Operand::Local(lid(2)),
                        Operand::Local(lid(3)),
                    ],
                ),
                end_borrow(1, 1),
                end_borrow(0, 0),
            ],
            ret(4),
        )],
        Type::Enum(sym(PUMP_RESULT)),
    )
}

fn process_stdout_chunk_wrapper() -> MirFunction {
    function(
        "process_stdout_chunk",
        WRAPPER_PROCESS_STDOUT_CHUNK,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::primitive(Primitive::Buffer)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::ProcessStdoutChunk,
                    Some(1),
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::primitive(Primitive::Buffer),
    )
}

fn process_stderr_chunk_wrapper() -> MirFunction {
    function(
        "process_stderr_chunk",
        WRAPPER_PROCESS_STDERR_CHUNK,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::primitive(Primitive::Buffer)),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::ProcessStderrChunk,
                    Some(1),
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::primitive(Primitive::Buffer),
    )
}

fn process_close_stdin_wrapper() -> MirFunction {
    function(
        "process_close_stdin",
        WRAPPER_PROCESS_CLOSE_STDIN,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Mut),
            local(Type::Enum(sym(CLOSE_STDIN_RESULT))),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(
                    EnvOp::ProcessCloseStdin,
                    Some(1),
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(CLOSE_STDIN_RESULT)),
    )
}

fn process_exited_wrapper() -> MirFunction {
    function(
        "process_exited",
        WRAPPER_PROCESS_EXITED,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessExited, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::bool(),
    )
}

fn process_done_wrapper() -> MirFunction {
    function(
        "process_done",
        WRAPPER_PROCESS_DONE,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessDone, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::bool(),
    )
}

fn process_finish_wrapper() -> MirFunction {
    function(
        "process_finish",
        WRAPPER_PROCESS_FINISH,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Mut),
            local(Type::Enum(sym(FINISH_RESULT))),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(EnvOp::ProcessFinish, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(FINISH_RESULT)),
    )
}

fn process_cancel_wrapper() -> MirFunction {
    function(
        "process_cancel",
        WRAPPER_PROCESS_CANCEL,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Mut),
            local(Type::Enum(sym(FINISH_RESULT))),
        ],
        vec![block(
            vec![
                borrow_mut(0, 0),
                env_call(EnvOp::ProcessCancel, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::Enum(sym(FINISH_RESULT)),
    )
}

fn process_stdin_closed_wrapper() -> MirFunction {
    function(
        "process_stdin_closed",
        WRAPPER_PROCESS_STDIN_CLOSED,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::ProcessStdinClosed,
                    Some(1),
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, 0),
            ],
            ret(1),
        )],
        Type::bool(),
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
            json_parse_wrapper(),
            json_serialize_wrapper(),
            json_field_wrapper(),
            json_at_wrapper(),
            json_as_string_wrapper(),
            json_as_int_wrapper(),
            json_as_bool_wrapper(),
            json_is_null_wrapper(),
            process_run_wrapper(),
            process_stdout_wrapper(),
            process_stderr_wrapper(),
            process_status_wrapper(),
            process_run_with_limit_wrapper(),
            process_run_streamed_wrapper(),
            process_spawn_wrapper(),
            process_pump_wrapper(),
            process_stdout_chunk_wrapper(),
            process_stderr_chunk_wrapper(),
            process_close_stdin_wrapper(),
            process_exited_wrapper(),
            process_done_wrapper(),
            process_finish_wrapper(),
            process_cancel_wrapper(),
            process_stdin_closed_wrapper(),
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
fn all_thirty_two_wrappers_verify_with_grants() {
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
    extra.enums.insert(
        CanonicalType::Nominal(yom_types::CompilerNominal::InputError),
        sym(77),
    );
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

/// The `(dest, args)` of the first call in a cloned wrapper, for
/// arity/mode forgeries.
fn env_call_parts(function: &mut MirFunction) -> (&mut Option<LocalId>, &mut Vec<Operand>) {
    function.blocks[0]
        .instructions
        .iter_mut()
        .find_map(|instruction| match &mut instruction.kind {
            InstructionKind::Call { dest, args, .. } => Some((dest, args)),
            _ => None,
        })
        .expect("wrapper has a call")
}

#[test]
fn json_call_without_grants_is_rejected() {
    // Default verification grants no operations at all.
    let module = module_with(canonical_enums(), vec![json_parse_wrapper()]);
    expect_invalid_default(&module, "has no grant");

    // A grant context without a parse wrapper authorizes nothing:
    // the call's operation has no granted wrapper to authorize it.
    let mut ungranted = grants();
    ungranted.wrappers.remove(&sym(WRAPPER_JSON_PARSE));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_parse_wrapper()]),
        &ungranted,
        "no granted wrapper for it is present",
    );
}

#[test]
fn json_wrong_wrapper_is_rejected() {
    // The serialize wrapper's symbol authorizes only serialize; an
    // `is_null` call inside it is a target substitution.
    let forged = function(
        "json_serialize",
        WRAPPER_JSON_SERIALIZE,
        vec![lid(0)],
        vec![
            param_local(Type::JsonValue, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonIsNull, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "is not authorized");

    // A perfectly shaped parse call inside the `get` wrapper still
    // has no authority.
    let forged = function(
        "env_get",
        WRAPPER_GET,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(PARSE_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::JsonParse, Some(1), vec![Operand::Local(lid(0))]),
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
fn json_arity_destination_and_mode_forgeries_are_rejected() {
    // Arity: too few and too many arguments for `parse`.
    for actual in [0usize, 2] {
        let mut forged = json_parse_wrapper();
        let (_dest, args) = env_call_parts(&mut forged);
        args.resize(actual, Operand::Const(ConstValue::Int(0)));
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "expects 1 argument");
    }

    // Missing destination on the non-void parse operation.
    let mut forged = json_parse_wrapper();
    let (dest, _args) = env_call_parts(&mut forged);
    *dest = None;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "requires exactly one destination");

    // Wrong destination type on parse.
    let mut forged = json_parse_wrapper();
    forged.locals[1].ty = Type::primitive(Primitive::String);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "destination type");

    // Mode: the `serialize` parameter is read-only; declaring the
    // wrapper parameter `mut` breaks the reviewed signature.
    let mut forged = json_serialize_wrapper();
    forged.locals[0] = param_local(Type::JsonValue, ParamMode::Mut);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");

    // Marker window: both read arguments of `field` need shared
    // borrow markers; a bare call has neither.
    let mut forged = json_field_wrapper();
    forged.blocks[0]
        .instructions
        .retain(|instruction| matches!(instruction.kind, InstructionKind::Call { .. }));
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "missing borrow markers");

    // Marker kind: an exclusive window where the read-only
    // operation requires a shared borrow.
    let mut forged = json_serialize_wrapper();
    forged.blocks[0].instructions[0].kind = InstructionKind::BorrowMut {
        arg_index: 0,
        local: lid(0),
    };
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "do not match the callee signature");
}

#[test]
fn json_error_layout_forgeries_are_rejected() {
    // Wrong physical size (expected 16: u32 tag, `int` payload at
    // offset 8 when present, alignment 8).
    let mut enums = canonical_enums();
    enums[7].layout.size = 8;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` layout size 8 does not match expected 16",
    );

    // Wrong payload offset (the detail payload sits at offset 8,
    // after the tag and its padding).
    let mut enums = canonical_enums();
    enums[7].payload_offset = 4;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` payload offset 4 does not match expected 8",
    );

    // Misplaced detail field.
    let mut enums = canonical_enums();
    enums[7].variants[0].payload[0].offset = 4;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` variant `InvalidSyntax` field 0 offset 4 \
         does not match expected 8",
    );

    // Wrong alignment.
    let mut enums = canonical_enums();
    enums[7].layout.align = 4;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` layout alignment 4 does not match expected 8",
    );

    // `JsonError` is Copy (unit variants and `int` payloads only).
    let mut enums = canonical_enums();
    enums[7].copyable = false;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` copyable false does not match expected true",
    );
}

#[test]
fn json_error_variant_forgeries_are_rejected() {
    // Wrong discriminant.
    let mut enums = canonical_enums();
    enums[7].variants[1].discriminant = 9;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `TrailingData` has discriminant 9, expected 1",
    );

    // Duplicate name and discriminant in place of `OutOfRange`.
    let mut enums = canonical_enums();
    enums[7].variants[8].name = "WrongKind".to_owned();
    enums[7].variants[8].discriminant = 6;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant 8 is named `WrongKind`, expected `OutOfRange`",
    );

    // Missing variant.
    let mut enums = canonical_enums();
    enums[7].variants.pop();
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` has 8 variant(s), expected 9",
    );

    // Extra variant.
    let mut enums = canonical_enums();
    enums[7].variants.push(unit_variant("Bogus", 9));
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `JsonError` has 10 variant(s), expected 9",
    );
}

#[test]
fn json_error_payload_forgeries_are_rejected() {
    // Detail payload of the wrong scalar type.
    let mut enums = canonical_enums();
    enums[7].variants[0].payload[0].ty = Type::bool();
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `InvalidSyntax` field 0 has type",
    );

    // Detail payload replaced by a handle type.
    let mut enums = canonical_enums();
    enums[7].variants[5].payload[0].ty = Type::primitive(Primitive::String);
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `InvalidText` field 0 has type",
    );

    // Missing detail payload.
    let mut enums = canonical_enums();
    enums[7].variants[2] = unit_variant("DuplicateKey", 2);
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `DuplicateKey` has 0 payload field(s), expected 1",
    );

    // A unit variant gains the detail payload.
    let mut enums = canonical_enums();
    enums[7].variants[6] = payload_variant("WrongKind", 6, Type::int());
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `WrongKind` has 1 payload field(s), expected 0",
    );

    // The detail payload swapped with a unit variant's (empty) one.
    let mut enums = canonical_enums();
    let (first, rest) = enums[7].variants.split_at_mut(1);
    std::mem::swap(&mut first[0].payload, &mut rest[5].payload);
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `InvalidSyntax` has 0 payload field(s), expected 1",
    );
}

#[test]
fn json_value_owner_forgeries_are_rejected() {
    // The parse `Ok` payload swapped with another sealed owner (or
    // a string handle): only the `JsonValue` handle is canonical.
    for forged_ty in [
        Type::ProcessOutput,
        Type::Arguments,
        Type::primitive(Primitive::String),
    ] {
        let mut enums = canonical_enums();
        enums[8].variants[0].payload[0].ty = forged_ty;
        expect_invalid(
            &module_with(enums, vec![json_parse_wrapper()]),
            "variant `Ok` field 0",
        );
    }

    // The `Option[JsonValue]` payload swapped with `ProcessOutput`.
    let mut enums = canonical_enums();
    enums[9].variants[1].payload[0].ty = Type::ProcessOutput;
    expect_invalid(
        &module_with(enums, vec![json_field_wrapper()]),
        "variant `Some` field 0",
    );

    // A `ProcessOutput` parameter in place of the `JsonValue`
    // parameter breaks the wrapper signature.
    let mut forged = json_serialize_wrapper();
    forged.locals[0].ty = Type::ProcessOutput;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");
}

#[test]
fn json_option_nested_shape_forgeries_are_rejected() {
    // Flattened success: `Ok` carries the `JsonValue` directly
    // instead of the nested `Option[JsonValue]` enum.
    let mut enums = canonical_enums();
    enums[10].variants[0].payload[0].ty = Type::JsonValue;
    expect_invalid(
        &module_with(enums, vec![json_field_wrapper()]),
        "variant `Ok` field 0",
    );

    // Wrong nested enum identity: `Ok` carries `Option[string]`.
    let mut enums = canonical_enums();
    enums[10].variants[0].payload[0].ty = Type::Enum(sym(STRING_OPTION));
    expect_invalid(
        &module_with(enums, vec![json_field_wrapper()]),
        "variant `Ok` field 0",
    );

    // Wrong nested enum identity: `Ok` carries the parse result.
    let mut enums = canonical_enums();
    enums[10].variants[0].payload[0].ty = Type::Enum(sym(PARSE_RESULT));
    expect_invalid(
        &module_with(enums, vec![json_at_wrapper()]),
        "variant `Ok` field 0",
    );

    // The option's own payload is not the sealed owner.
    let mut enums = canonical_enums();
    enums[9].variants[1].payload[0].ty = Type::primitive(Primitive::String);
    expect_invalid(
        &module_with(enums, vec![json_field_wrapper()]),
        "variant `Some` field 0",
    );
}

#[test]
fn json_result_shape_forgeries_are_rejected() {
    // Parse `Err` carries the wrong error enum identity.
    let mut enums = canonical_enums();
    enums[8].variants[1].payload[0].ty = Type::Enum(sym(ENV_ERROR));
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "variant `Err` field 0",
    );

    // `as_string` success carries the wrong scalar type.
    let mut enums = canonical_enums();
    enums[11].variants[0].payload[0].ty = Type::int();
    expect_invalid(
        &module_with(enums, vec![json_as_string_wrapper()]),
        "variant `Ok` field 0",
    );

    // `as_string` `Err` carries `FileError` instead of `JsonError`.
    let mut enums = canonical_enums();
    enums[11].variants[1].payload[0].ty = Type::Enum(sym(FILE_ERROR));
    expect_invalid(
        &module_with(enums, vec![json_as_string_wrapper()]),
        "variant `Err` field 0",
    );

    // `as_int` success carries `bool` instead of `int`.
    let mut enums = canonical_enums();
    enums[12].variants[0].payload[0].ty = Type::bool();
    expect_invalid(
        &module_with(enums, vec![json_as_int_wrapper()]),
        "variant `Ok` field 0",
    );

    // `as_bool` success carries `int` instead of `bool`.
    let mut enums = canonical_enums();
    enums[13].variants[0].payload[0].ty = Type::int();
    expect_invalid(
        &module_with(enums, vec![json_as_bool_wrapper()]),
        "variant `Ok` field 0",
    );
}

#[test]
fn json_copyability_forgeries_are_rejected() {
    // `JsonValue` is a non-Copy sealed owner, so the parse result
    // and the JSON option are not Copy.
    let mut enums = canonical_enums();
    enums[8].copyable = true;
    expect_invalid(
        &module_with(enums, vec![json_parse_wrapper()]),
        "env grant `Result[JsonValue, JsonError]` copyable true \
         does not match expected false",
    );

    let mut enums = canonical_enums();
    enums[9].copyable = true;
    expect_invalid(
        &module_with(enums, vec![json_field_wrapper()]),
        "env grant `Option[JsonValue]` copyable true \
         does not match expected false",
    );

    // `Result[int, JsonError]` is Copy (`int` and `JsonError`).
    let mut enums = canonical_enums();
    enums[12].copyable = false;
    expect_invalid(
        &module_with(enums, vec![json_as_int_wrapper()]),
        "env grant `Result[int, JsonError]` copyable false \
         does not match expected true",
    );
}

#[test]
fn missing_json_grants_are_rejected() {
    // The nested `JsonError` grant is absent, so no JSON result
    // can be named at its exact shape.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_parse_wrapper()]),
        &grants_without(&json_error_key()),
        "env grant `JsonError` canonical type is missing",
    );

    // The nested `Option[JsonValue]` grant is absent for `field`.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_field_wrapper()]),
        &grants_without(&json_option_key()),
        "env grant `Option[JsonValue]` canonical type is missing",
    );

    // A JSON result grant itself is absent.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_parse_wrapper()]),
        &grants_without(&parse_result_key()),
        "Result[JsonValue, JsonError]` canonical type is missing",
    );

    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_at_wrapper()]),
        &grants_without(&json_field_result_key()),
        "Result[Option[JsonValue], JsonError]` canonical type is missing",
    );

    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_as_int_wrapper()]),
        &grants_without(&as_int_result_key()),
        "Result[int, JsonError]` canonical type is missing",
    );
}

#[test]
fn json_grant_symbol_collision_is_rejected() {
    // Two distinct canonical types granted one symbol: `JsonError`
    // and `Option[JsonValue]` may not alias.
    let mut collided = grants();
    let _ = collided.enums.insert(json_error_key(), sym(JSON_OPTION));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_field_wrapper()]),
        &collided,
        "env grant symbol collision",
    );
}

#[test]
fn strict_unrelated_json_grant_is_rejected() {
    // A granted canonical whose symbol is absent from the module
    // is rejected even though the module never uses it.
    let mut extra = grants();
    extra.enums.insert(
        CanonicalType::Nominal(yom_types::CompilerNominal::InputError),
        sym(77),
    );
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_parse_wrapper()]),
        &extra,
        "is not present in the module enums",
    );

    // The sealed `JsonValue` owner is not an enum shape: granting
    // it an enum symbol is underivable and rejected outright.
    let mut extra = grants();
    extra.enums.insert(json_value_key(), sym(78));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![json_parse_wrapper()]),
        &extra,
        "is not a grantable enum shape",
    );
}

#[test]
fn process_call_without_grants_is_rejected() {
    // Default verification grants no operations at all.
    let module = module_with(canonical_enums(), vec![process_run_wrapper()]);
    expect_invalid_default(&module, "has no grant");

    // A grant context without a run wrapper authorizes nothing.
    let mut ungranted = grants();
    ungranted.wrappers.remove(&sym(WRAPPER_PROCESS_RUN));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_run_wrapper()]),
        &ungranted,
        "no granted wrapper for it is present",
    );
}

#[test]
fn process_wrong_wrapper_is_rejected() {
    // The stdout wrapper's symbol authorizes only stdout; a
    // status call inside it is a target substitution.
    let forged = function(
        "process_stdout",
        WRAPPER_PROCESS_STDOUT,
        vec![lid(0)],
        vec![
            param_local(Type::ProcessOutput, ParamMode::Read),
            local(Type::Enum(sym(TERMINATION))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessStatus, Some(1), vec![Operand::Local(lid(0))]),
                end_borrow(0, 0),
            ],
            ret_none(),
        )],
        Type::void(),
    );
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "is not authorized");

    // A perfectly shaped run call inside the `get` wrapper still
    // has no authority.
    let forged = function(
        "env_get",
        WRAPPER_GET,
        vec![lid(0)],
        vec![
            param_local(Type::primitive(Primitive::String), ParamMode::Read),
            local(Type::Enum(sym(RUN_RESULT))),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(EnvOp::ProcessRun, Some(1), vec![Operand::Local(lid(0))]),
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
fn process_arity_destination_and_mode_forgeries_are_rejected() {
    // Arity: too few and too many arguments for `run`.
    for actual in [1usize, 3] {
        let mut forged = process_run_wrapper();
        let (_dest, args) = env_call_parts(&mut forged);
        args.resize(actual, Operand::Const(ConstValue::Int(0)));
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "expects 2 argument");
    }

    // Missing destination on the non-void stdout operation.
    let mut forged = process_stdout_wrapper();
    let (dest, _args) = env_call_parts(&mut forged);
    *dest = None;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "requires exactly one destination");

    // Wrong destination type on status.
    let mut forged = process_status_wrapper();
    forged.locals[1].ty = Type::primitive(Primitive::String);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "destination type");

    // Mode: the `stdout` parameter is read-only; declaring the
    // wrapper parameter `mut` breaks the reviewed signature.
    let mut forged = process_stdout_wrapper();
    forged.locals[0] = param_local(Type::ProcessOutput, ParamMode::Mut);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");

    // Marker window: both read arguments of `run` need shared
    // borrow markers; a bare call has neither.
    let mut forged = process_run_wrapper();
    forged.blocks[0]
        .instructions
        .retain(|instruction| matches!(instruction.kind, InstructionKind::Call { .. }));
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "missing borrow markers");

    // Marker kind: an exclusive window where the read-only
    // operation requires a shared borrow.
    let mut forged = process_stderr_wrapper();
    forged.blocks[0].instructions[0].kind = InstructionKind::BorrowMut {
        arg_index: 0,
        local: lid(0),
    };
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "do not match the callee signature");
}

#[test]
fn process_error_shape_forgeries_are_rejected() {
    // Wrong variant name at tag 3 (`Capture`).
    let mut enums = canonical_enums();
    enums[14].variants[3].name = "Bogus".to_owned();
    expect_invalid(
        &module_with(enums, vec![process_run_wrapper()]),
        "variant 3 is named `Bogus`, expected `Capture`",
    );

    // Extra variant.
    let mut enums = canonical_enums();
    enums[14].variants.push(unit_variant("Bogus", 5));
    expect_invalid(
        &module_with(enums, vec![process_run_wrapper()]),
        "env grant `ProcessError` has 6 variant(s), expected 5",
    );

    // `ProcessError` is Copy (unit variants only).
    let mut enums = canonical_enums();
    enums[14].copyable = false;
    expect_invalid(
        &module_with(enums, vec![process_run_wrapper()]),
        "env grant `ProcessError` copyable false does not match expected true",
    );
}

#[test]
fn termination_shape_forgeries_are_rejected() {
    // `Exited` loses its `int` payload.
    let mut enums = canonical_enums();
    enums[15].variants[0] = unit_variant("Exited", 0);
    expect_invalid(
        &module_with(enums, vec![process_status_wrapper()]),
        "variant `Exited` has 0 payload field(s), expected 1",
    );

    // `Signaled` payload of the wrong scalar type.
    let mut enums = canonical_enums();
    enums[15].variants[1].payload[0].ty = Type::bool();
    expect_invalid(
        &module_with(enums, vec![process_status_wrapper()]),
        "variant `Signaled` field 0 has type",
    );

    // Wrong discriminant.
    let mut enums = canonical_enums();
    enums[15].variants[1].discriminant = 9;
    expect_invalid(
        &module_with(enums, vec![process_status_wrapper()]),
        "variant `Signaled` has discriminant 9, expected 1",
    );

    // Wrong physical size (expected 16: u32 tag, `int` payload
    // at offset 8, alignment 8).
    let mut enums = canonical_enums();
    enums[15].layout.size = 8;
    expect_invalid(
        &module_with(enums, vec![process_status_wrapper()]),
        "env grant `Termination` layout size 8 does not match expected 16",
    );
}

#[test]
fn process_owner_forgeries_are_rejected() {
    // The run `Ok` payload swapped with another sealed owner (or
    // a string handle): only `ProcessOutput` is canonical.
    for forged_ty in [
        Type::Arguments,
        Type::JsonValue,
        Type::primitive(Primitive::String),
    ] {
        let mut enums = canonical_enums();
        enums[16].variants[0].payload[0].ty = forged_ty;
        expect_invalid(
            &module_with(enums, vec![process_run_wrapper()]),
            "variant `Ok` field 0",
        );
    }

    // An `Arguments` parameter in place of the `ProcessOutput`
    // parameter breaks the wrapper signature.
    let mut forged = process_stdout_wrapper();
    forged.locals[0].ty = Type::Arguments;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");
}

#[test]
fn missing_process_grants_are_rejected() {
    // The nested `ProcessError` grant is absent, so the run
    // result cannot be named at its exact shape.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_run_wrapper()]),
        &grants_without(&process_error_key()),
        "env grant `ProcessError` canonical type is missing",
    );

    // The `Termination` grant itself is absent for `status`.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_status_wrapper()]),
        &grants_without(&termination_key()),
        "env grant `Termination` canonical type is missing",
    );

    // The run result grant itself is absent.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_run_wrapper()]),
        &grants_without(&run_result_key()),
        "Result[ProcessOutput, ProcessError]` canonical type is missing",
    );
}

#[test]
fn run_with_limit_third_arg_forgeries_are_rejected() {
    // Arity: the `int` limit argument is required, and no fourth
    // argument may be smuggled in.
    for actual in [2usize, 4] {
        let mut forged = process_run_with_limit_wrapper();
        let (_dest, args) = env_call_parts(&mut forged);
        args.resize(actual, Operand::Const(ConstValue::Int(0)));
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "expects 3 argument");
    }

    // Forged third argument: the string executable local passed
    // where the `int` limit belongs.
    let mut forged = process_run_with_limit_wrapper();
    let (_dest, args) = env_call_parts(&mut forged);
    args[2] = Operand::Local(lid(0));
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "env call argument: expected `int`, found `string`");

    // Mode: the limit parameter is read-only; declaring the
    // wrapper parameter `mut` breaks the reviewed signature.
    let mut forged = process_run_with_limit_wrapper();
    forged.locals[2] = param_local(Type::int(), ParamMode::Mut);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");

    // The streamed run takes no limit argument at all.
    let mut forged = process_run_streamed_wrapper();
    let (_dest, args) = env_call_parts(&mut forged);
    args.push(Operand::Const(ConstValue::Int(8)));
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "expects 2 argument");
}

#[test]
fn envop_tables_append_child_operations_in_exact_order() {
    // ADR-031 appends ten operations after the existing
    // twenty-two: `ALL` grows 22 -> 32 and `PROCESS` 6 -> 16 with
    // the prefix (hence every existing descriptor index) unchanged.
    assert_eq!(EnvOp::ALL.len(), 38);
    assert_eq!(EnvOp::PROCESS.len(), 16);
    let appended = [
        EnvOp::ProcessSpawn,
        EnvOp::ProcessPump,
        EnvOp::ProcessStdoutChunk,
        EnvOp::ProcessStderrChunk,
        EnvOp::ProcessCloseStdin,
        EnvOp::ProcessExited,
        EnvOp::ProcessDone,
        EnvOp::ProcessFinish,
        EnvOp::ProcessCancel,
        EnvOp::ProcessStdinClosed,
    ];
    assert_eq!(&EnvOp::ALL[22..32], &appended[..]);
    assert_eq!(&EnvOp::PROCESS[6..], &appended[..]);
    assert_eq!(
        &EnvOp::PROCESS[..6],
        &[
            EnvOp::ProcessRun,
            EnvOp::ProcessStdout,
            EnvOp::ProcessStderr,
            EnvOp::ProcessStatus,
            EnvOp::ProcessRunWithLimit,
            EnvOp::ProcessRunStreamed,
        ][..]
    );
}

#[test]
fn child_process_call_without_grants_is_rejected() {
    // Default verification grants no operations at all.
    let module = module_with(canonical_enums(), vec![process_spawn_wrapper()]);
    expect_invalid_default(&module, "has no grant");

    // A grant context without a spawn wrapper authorizes nothing.
    let mut ungranted = grants();
    ungranted.wrappers.remove(&sym(WRAPPER_PROCESS_SPAWN));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_spawn_wrapper()]),
        &ungranted,
        "no granted wrapper for it is present",
    );
}

#[test]
fn child_process_wrong_wrapper_is_rejected() {
    // The exited wrapper's symbol authorizes only exited; a
    // perfectly shaped `stdin_closed` call inside it (same
    // signature) is still a target substitution.
    let forged = function(
        "process_exited",
        WRAPPER_PROCESS_EXITED,
        vec![lid(0)],
        vec![
            param_local(Type::Child, ParamMode::Read),
            local(Type::bool()),
        ],
        vec![block(
            vec![
                borrow(0, 0),
                env_call(
                    EnvOp::ProcessStdinClosed,
                    Some(1),
                    vec![Operand::Local(lid(0))],
                ),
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
fn child_process_arity_destination_and_mode_forgeries_are_rejected() {
    // Arity: `pump` takes exactly four arguments (child, input,
    // offset, timeout); dropping or adding one is rejected.
    for actual in [3usize, 5] {
        let mut forged = process_pump_wrapper();
        let (_dest, args) = env_call_parts(&mut forged);
        args.resize(actual, Operand::Const(ConstValue::Int(0)));
        let module = module_with(canonical_enums(), vec![forged]);
        expect_invalid(&module, "expects 4 argument");
    }

    // Mode: `pump` drives the child exclusively; declaring the
    // wrapper parameter read-only breaks the reviewed signature.
    let mut forged = process_pump_wrapper();
    forged.locals[0] = param_local(Type::Child, ParamMode::Read);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");

    // Missing destination on `close_stdin`, whose unit success
    // still travels inside a `Result[void, ProcessError]`.
    let mut forged = process_close_stdin_wrapper();
    let (dest, _args) = env_call_parts(&mut forged);
    *dest = None;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "requires exactly one destination");

    // Wrong destination type on the `stdin_closed` predicate.
    let mut forged = process_stdin_closed_wrapper();
    forged.locals[1].ty = Type::primitive(Primitive::String);
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "destination type");

    // Marker window: `pump` needs the exclusive child window and
    // the shared buffer window; a bare call has neither.
    let mut forged = process_pump_wrapper();
    forged.blocks[0]
        .instructions
        .retain(|instruction| matches!(instruction.kind, InstructionKind::Call { .. }));
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "missing borrow markers");

    // Marker kind: an exclusive window where the read-only
    // `exited` predicate requires a shared borrow.
    let mut forged = process_exited_wrapper();
    forged.blocks[0].instructions[0].kind = InstructionKind::BorrowMut {
        arg_index: 0,
        local: lid(0),
    };
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "do not match the callee signature");
}

#[test]
fn child_process_shape_and_owner_forgeries_are_rejected() {
    // The spawn `Ok` payload swapped with another sealed owner:
    // only the `Child` handle is canonical.
    let mut enums = canonical_enums();
    enums[17].variants[0].payload[0].ty = Type::ProcessOutput;
    expect_invalid(
        &module_with(enums, vec![process_spawn_wrapper()]),
        "variant `Ok` field 0",
    );

    // `Child` is never Copy, so the spawn result is not Copy.
    let mut enums = canonical_enums();
    enums[17].copyable = true;
    expect_invalid(
        &module_with(enums, vec![process_spawn_wrapper()]),
        "env grant `Result[Child, ProcessError]` copyable true \
         does not match expected false",
    );

    // The finish `Err` payload carries the wrong error identity.
    let mut enums = canonical_enums();
    enums[20].variants[1].payload[0].ty = Type::Enum(sym(ENV_ERROR));
    expect_invalid(
        &module_with(enums, vec![process_finish_wrapper()]),
        "variant `Err` field 0",
    );

    // A `ProcessOutput` parameter in place of the `Child`
    // parameter breaks the pump wrapper signature.
    let mut forged = process_pump_wrapper();
    forged.locals[0].ty = Type::ProcessOutput;
    let module = module_with(canonical_enums(), vec![forged]);
    expect_invalid(&module, "signature does not match");
}

#[test]
fn missing_child_process_grants_are_rejected() {
    // The spawn result grant itself is absent.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_spawn_wrapper()]),
        &grants_without(&spawn_result_key()),
        "Result[Child, ProcessError]` canonical type is missing",
    );

    // The pump result grant itself is absent.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_pump_wrapper()]),
        &grants_without(&pump_result_key()),
        "Result[int, ProcessError]` canonical type is missing",
    );

    // The nested `Termination` grant is absent for `finish`, even
    // though the finish result grant is present.
    expect_invalid_with(
        &module_with(canonical_enums(), vec![process_finish_wrapper()]),
        &grants_without(&termination_key()),
        "env grant `Termination` canonical type is missing",
    );
}

#[test]
fn f06_binary_grant_mode_owner_and_destination() {
    let mut wrapper = write_text_wrapper();
    wrapper.locals[1] = param_local(Type::primitive(Primitive::Buffer), ParamMode::Read);
    wrapper.blocks[0].instructions[2] = env_call(
        EnvOp::WriteBytes,
        Some(2),
        vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
    );
    let mut granted = grants();
    granted
        .wrappers
        .insert(sym(WRAPPER_WRITE_TEXT), EnvOp::WriteBytes);
    let module = module_with(canonical_enums(), vec![wrapper.clone()]);
    verify_module_with_env(&module, &granted).unwrap();
    expect_invalid(&module, "signature does not match");
    for (ty, mode) in [
        (Type::Arguments, ParamMode::Read),
        (Type::primitive(Primitive::String), ParamMode::Read),
        (Type::primitive(Primitive::Buffer), ParamMode::Mut),
    ] {
        let mut bad = wrapper.clone();
        bad.locals[1] = param_local(ty, mode);
        expect_invalid_with(
            &module_with(canonical_enums(), vec![bad]),
            &granted,
            "signature does not match",
        );
    }
    wrapper.locals[2].ty = Type::Enum(sym(READ_TEXT_RESULT));
    expect_invalid_with(
        &module_with(canonical_enums(), vec![wrapper]),
        &granted,
        "destination type",
    );
}
