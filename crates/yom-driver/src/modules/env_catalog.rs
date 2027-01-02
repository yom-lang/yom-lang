//! Bundled `std.env` signatures, grants and catalog rejection tests.

use std::collections::HashSet;

use super::{
    BUNDLED_MODULES, BundledModuleSource, ENV_TRUSTED_OPS, JSON_TRUSTED_OPS, load_bundled_modules,
    validate_bundled_module, validate_env_trusted_grant,
};
use yom_diagnostics::Diagnostic;
use yom_hir::{CallTarget, ParamMode};
use yom_lexer::lex;
use yom_parser::{ParseResult, parse};
use yom_resolve::TrustedPrivateOp;
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_types::{CanonicalType, EnvOp, OsEnum, Primitive};

const VALID_ENV_FUNCTIONS: [&str; 6] = [
    "pub fn args() -> Result[Arguments, EnvError]:\n    return __env_args()",
    "pub fn empty_args() -> Arguments:\n    return __env_empty_args()",
    "pub fn append(mut args: Arguments, take value: string):\n    __env_append(mut args, move value)",
    "pub fn count(args: Arguments) -> int:\n    return __env_count(args)",
    "pub fn at(args: Arguments, index: int) -> Option[string]:\n    return __env_at(args, index)",
    "pub fn get(name: string) -> Result[Option[string], EnvError]:\n    return __env_get(name)",
];

const NO_TRUSTED_OPS: &[TrustedPrivateOp] = &[];
const ONE_ENV_OP: &[TrustedPrivateOp] = &[TrustedPrivateOp::EnvArgs];
const ENV_PLUS_WRITE_OP: &[TrustedPrivateOp] = &[
    TrustedPrivateOp::EnvArgs,
    TrustedPrivateOp::EnvEmptyArgs,
    TrustedPrivateOp::EnvAppend,
    TrustedPrivateOp::EnvCount,
    TrustedPrivateOp::EnvAt,
    TrustedPrivateOp::EnvGet,
    TrustedPrivateOp::WriteStdout,
];

fn parse_source(source: &str) -> ParseResult {
    let mut sources = SourceMap::new();
    let id = sources.add_file("test.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    parsed
}

fn env_source(functions: &[&str]) -> String {
    if functions.is_empty() {
        String::new()
    } else {
        format!("{}\n", functions.join("\n\n"))
    }
}

fn env_diagnostics(source: &str) -> Vec<Diagnostic> {
    let parsed = parse_source(source);
    validate_bundled_module("std.env", &parsed)
}

fn assert_env_rejected(label: &str, source: &str) {
    let diagnostics = env_diagnostics(source);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E2024"),
        "{label}: expected E2024, got {diagnostics:?}"
    );
}

fn test_span() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
}

fn canonical_primitive(primitive: Primitive) -> CanonicalType {
    CanonicalType::Primitive(primitive)
}

fn canonical_result(success: CanonicalType, error: CanonicalType) -> CanonicalType {
    CanonicalType::Result(Box::new(success), Box::new(error))
}

fn canonical_option(payload: CanonicalType) -> CanonicalType {
    CanonicalType::Option(Box::new(payload))
}

#[test]
fn env_op_descriptor_table_matches_adr_029() {
    let span = test_span();
    let names: HashSet<&str> = EnvOp::ALL.into_iter().map(|op| op.name()).collect();
    assert_eq!(EnvOp::ALL.len(), 38);
    // `at` is shared by std.env and std.json as a public wrapper name.
    assert_eq!(names.len(), 37);
    assert!(names.contains("parse") && names.contains("is_null"));
    let trusted: HashSet<TrustedPrivateOp> =
        EnvOp::ALL.into_iter().map(|op| op.trusted()).collect();
    assert_eq!(trusted.len(), 38);

    for op in EnvOp::ALL {
        let process_result =
            |value| canonical_result(value, CanonicalType::Os(OsEnum::ProcessError));
        macro_rules! child_op {
            ($variant:ident, $name:literal, $mode:ident, $result:expr) => {
                (
                    TrustedPrivateOp::$variant,
                    $name,
                    concat!("__process_", $name),
                    vec![CanonicalType::Child],
                    vec![ParamMode::$mode],
                    $result,
                    vec!["child"],
                )
            };
        }
        let (
            expected_trusted,
            expected_name,
            private_name,
            expected_params,
            expected_modes,
            expected_return,
            expected_names,
        ): (
            TrustedPrivateOp,
            &str,
            &str,
            Vec<CanonicalType>,
            Vec<ParamMode>,
            CanonicalType,
            Vec<&str>,
        ) = match op {
            EnvOp::Args => (
                TrustedPrivateOp::EnvArgs,
                "args",
                "__env_args",
                Vec::new(),
                Vec::new(),
                canonical_result(
                    CanonicalType::Arguments,
                    CanonicalType::Os(OsEnum::EnvError),
                ),
                Vec::new(),
            ),
            EnvOp::EmptyArgs => (
                TrustedPrivateOp::EnvEmptyArgs,
                "empty_args",
                "__env_empty_args",
                Vec::new(),
                Vec::new(),
                CanonicalType::Arguments,
                Vec::new(),
            ),
            EnvOp::Append => (
                TrustedPrivateOp::EnvAppend,
                "append",
                "__env_append",
                vec![
                    CanonicalType::Arguments,
                    canonical_primitive(Primitive::String),
                ],
                vec![ParamMode::Mut, ParamMode::Take],
                canonical_primitive(Primitive::Void),
                vec!["args", "value"],
            ),
            EnvOp::Count => (
                TrustedPrivateOp::EnvCount,
                "count",
                "__env_count",
                vec![CanonicalType::Arguments],
                vec![ParamMode::Read],
                canonical_primitive(Primitive::Int),
                vec!["args"],
            ),
            EnvOp::At => (
                TrustedPrivateOp::EnvAt,
                "at",
                "__env_at",
                vec![
                    CanonicalType::Arguments,
                    canonical_primitive(Primitive::Int),
                ],
                vec![ParamMode::Read, ParamMode::Read],
                canonical_option(canonical_primitive(Primitive::String)),
                vec!["args", "index"],
            ),
            EnvOp::Get => (
                TrustedPrivateOp::EnvGet,
                "get",
                "__env_get",
                vec![canonical_primitive(Primitive::String)],
                vec![ParamMode::Read],
                canonical_result(
                    canonical_option(canonical_primitive(Primitive::String)),
                    CanonicalType::Os(OsEnum::EnvError),
                ),
                vec!["name"],
            ),
            EnvOp::ReadBytes => (
                TrustedPrivateOp::FsReadBytes,
                "read_bytes_with_limit",
                "__fs_read_bytes",
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                vec![ParamMode::Read, ParamMode::Read],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Buffer)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
                vec!["path", "max_bytes"],
            ),
            EnvOp::WriteBytes => (
                TrustedPrivateOp::FsWriteBytes,
                "write_bytes",
                "__fs_write_bytes",
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Primitive(Primitive::Buffer),
                ],
                vec![ParamMode::Read, ParamMode::Read],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Void)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
                vec!["path", "data"],
            ),
            EnvOp::BufferStore => (
                TrustedPrivateOp::BufferStore,
                "buffer_store",
                "__buffer_store",
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::U8),
                ],
                vec![ParamMode::Mut, ParamMode::Read, ParamMode::Read],
                CanonicalType::Primitive(Primitive::Void),
                vec!["data", "index", "value"],
            ),
            EnvOp::BufferReserve => (
                TrustedPrivateOp::BufferReserve,
                "buffer_reserve",
                "__buffer_reserve",
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                vec![ParamMode::Mut, ParamMode::Read],
                CanonicalType::Primitive(Primitive::Void),
                vec!["data", "additional"],
            ),
            EnvOp::BufferAppendRange => (
                TrustedPrivateOp::BufferAppendRange,
                "buffer_append_range",
                "__buffer_append_range",
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                vec![
                    ParamMode::Mut,
                    ParamMode::Read,
                    ParamMode::Read,
                    ParamMode::Read,
                ],
                CanonicalType::Primitive(Primitive::Void),
                vec!["data", "source", "start", "count"],
            ),
            EnvOp::BufferCopyWithin => (
                TrustedPrivateOp::BufferCopyWithin,
                "buffer_copy_within",
                "__buffer_copy_within",
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                vec![
                    ParamMode::Mut,
                    ParamMode::Read,
                    ParamMode::Read,
                    ParamMode::Read,
                ],
                CanonicalType::Primitive(Primitive::Void),
                vec!["data", "source", "destination", "count"],
            ),
            EnvOp::ReadText => (
                TrustedPrivateOp::FsReadText,
                "read_text",
                "__fs_read_text",
                vec![canonical_primitive(Primitive::String)],
                vec![ParamMode::Read],
                canonical_result(
                    canonical_primitive(Primitive::String),
                    CanonicalType::Os(OsEnum::FileError),
                ),
                vec!["path"],
            ),
            EnvOp::WriteText => (
                TrustedPrivateOp::FsWriteText,
                "write_text",
                "__fs_write_text",
                vec![canonical_primitive(Primitive::String); 2],
                vec![ParamMode::Read; 2],
                canonical_result(
                    canonical_primitive(Primitive::Void),
                    CanonicalType::Os(OsEnum::FileError),
                ),
                vec!["path", "text"],
            ),
            EnvOp::JsonParse => (
                TrustedPrivateOp::JsonParse,
                "parse",
                "__json_parse",
                vec![canonical_primitive(Primitive::String)],
                vec![ParamMode::Read],
                canonical_result(CanonicalType::JsonValue, CanonicalType::JsonError),
                vec!["text"],
            ),
            EnvOp::JsonSerialize => (
                TrustedPrivateOp::JsonSerialize,
                "serialize",
                "__json_serialize",
                vec![CanonicalType::JsonValue],
                vec![ParamMode::Read],
                canonical_primitive(Primitive::String),
                vec!["value"],
            ),
            EnvOp::JsonField => (
                TrustedPrivateOp::JsonField,
                "field",
                "__json_field",
                vec![
                    CanonicalType::JsonValue,
                    canonical_primitive(Primitive::String),
                ],
                vec![ParamMode::Read; 2],
                canonical_result(
                    canonical_option(CanonicalType::JsonValue),
                    CanonicalType::JsonError,
                ),
                vec!["value", "key"],
            ),
            EnvOp::JsonAt => (
                TrustedPrivateOp::JsonAt,
                "at",
                "__json_at",
                vec![
                    CanonicalType::JsonValue,
                    canonical_primitive(Primitive::Int),
                ],
                vec![ParamMode::Read; 2],
                canonical_result(
                    canonical_option(CanonicalType::JsonValue),
                    CanonicalType::JsonError,
                ),
                vec!["value", "index"],
            ),
            EnvOp::JsonAsString => (
                TrustedPrivateOp::JsonAsString,
                "as_string",
                "__json_as_string",
                vec![CanonicalType::JsonValue],
                vec![ParamMode::Read],
                canonical_result(
                    canonical_primitive(Primitive::String),
                    CanonicalType::JsonError,
                ),
                vec!["value"],
            ),
            EnvOp::JsonAsInt => (
                TrustedPrivateOp::JsonAsInt,
                "as_int",
                "__json_as_int",
                vec![CanonicalType::JsonValue],
                vec![ParamMode::Read],
                canonical_result(
                    canonical_primitive(Primitive::Int),
                    CanonicalType::JsonError,
                ),
                vec!["value"],
            ),
            EnvOp::JsonAsBool => (
                TrustedPrivateOp::JsonAsBool,
                "as_bool",
                "__json_as_bool",
                vec![CanonicalType::JsonValue],
                vec![ParamMode::Read],
                canonical_result(
                    canonical_primitive(Primitive::Bool),
                    CanonicalType::JsonError,
                ),
                vec!["value"],
            ),
            EnvOp::ProcessRun => (
                TrustedPrivateOp::ProcessRun,
                "run",
                "__process_run",
                vec![
                    canonical_primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                vec![ParamMode::Read, ParamMode::Read],
                canonical_result(
                    CanonicalType::ProcessOutput,
                    CanonicalType::Os(OsEnum::ProcessError),
                ),
                vec!["executable", "args"],
            ),
            EnvOp::ProcessRunWithLimit => (
                TrustedPrivateOp::ProcessRunWithLimit,
                "run_with_limit",
                "__process_run_with_limit",
                vec![
                    canonical_primitive(Primitive::String),
                    CanonicalType::Arguments,
                    canonical_primitive(Primitive::Int),
                ],
                vec![ParamMode::Read; 3],
                canonical_result(
                    CanonicalType::ProcessOutput,
                    CanonicalType::Os(OsEnum::ProcessError),
                ),
                vec!["executable", "args", "max_bytes"],
            ),
            EnvOp::ProcessRunStreamed => (
                TrustedPrivateOp::ProcessRunStreamed,
                "run_streamed",
                "__process_run_streamed",
                vec![
                    canonical_primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                vec![ParamMode::Read; 2],
                canonical_result(
                    CanonicalType::ProcessOutput,
                    CanonicalType::Os(OsEnum::ProcessError),
                ),
                vec!["executable", "args"],
            ),
            EnvOp::ProcessStdout => (
                TrustedPrivateOp::ProcessStdout,
                "stdout",
                "__process_stdout",
                vec![CanonicalType::ProcessOutput],
                vec![ParamMode::Read],
                canonical_primitive(Primitive::Buffer),
                vec!["output"],
            ),
            EnvOp::ProcessStderr => (
                TrustedPrivateOp::ProcessStderr,
                "stderr",
                "__process_stderr",
                vec![CanonicalType::ProcessOutput],
                vec![ParamMode::Read],
                canonical_primitive(Primitive::Buffer),
                vec!["output"],
            ),
            EnvOp::ProcessStatus => (
                TrustedPrivateOp::ProcessStatus,
                "status",
                "__process_status",
                vec![CanonicalType::ProcessOutput],
                vec![ParamMode::Read],
                CanonicalType::Os(OsEnum::Termination),
                vec!["output"],
            ),
            EnvOp::ProcessSpawn => (
                TrustedPrivateOp::ProcessSpawn,
                "spawn",
                "__process_spawn",
                vec![
                    canonical_primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                vec![ParamMode::Read; 2],
                process_result(CanonicalType::Child),
                vec!["executable", "args"],
            ),
            EnvOp::ProcessPump => (
                TrustedPrivateOp::ProcessPump,
                "pump",
                "__process_pump",
                vec![
                    CanonicalType::Child,
                    canonical_primitive(Primitive::Buffer),
                    canonical_primitive(Primitive::Int),
                    canonical_primitive(Primitive::Int),
                ],
                vec![
                    ParamMode::Mut,
                    ParamMode::Read,
                    ParamMode::Read,
                    ParamMode::Read,
                ],
                process_result(canonical_primitive(Primitive::Int)),
                vec!["child", "input", "offset", "timeout_ms"],
            ),
            EnvOp::ProcessStdoutChunk => child_op!(
                ProcessStdoutChunk,
                "stdout_chunk",
                Read,
                canonical_primitive(Primitive::Buffer)
            ),
            EnvOp::ProcessStderrChunk => child_op!(
                ProcessStderrChunk,
                "stderr_chunk",
                Read,
                canonical_primitive(Primitive::Buffer)
            ),
            EnvOp::ProcessCloseStdin => child_op!(
                ProcessCloseStdin,
                "close_stdin",
                Mut,
                process_result(canonical_primitive(Primitive::Void))
            ),
            EnvOp::ProcessExited => child_op!(
                ProcessExited,
                "exited",
                Read,
                canonical_primitive(Primitive::Bool)
            ),
            EnvOp::ProcessDone => child_op!(
                ProcessDone,
                "done",
                Read,
                canonical_primitive(Primitive::Bool)
            ),
            EnvOp::ProcessFinish => child_op!(
                ProcessFinish,
                "finish",
                Mut,
                process_result(CanonicalType::Os(OsEnum::Termination))
            ),
            EnvOp::ProcessCancel => child_op!(
                ProcessCancel,
                "cancel",
                Mut,
                process_result(CanonicalType::Os(OsEnum::Termination))
            ),
            EnvOp::ProcessStdinClosed => child_op!(
                ProcessStdinClosed,
                "stdin_closed",
                Read,
                canonical_primitive(Primitive::Bool)
            ),
            EnvOp::JsonIsNull => (
                TrustedPrivateOp::JsonIsNull,
                "is_null",
                "__json_is_null",
                vec![CanonicalType::JsonValue],
                vec![ParamMode::Read],
                canonical_primitive(Primitive::Bool),
                vec!["value"],
            ),
        };
        assert!(
            op.trusted() == expected_trusted,
            "{}: trusted identity",
            op.name()
        );
        assert_eq!(op.name(), expected_name);
        assert_eq!(expected_trusted.name(), private_name);
        assert_eq!(op.modes(), expected_modes.as_slice(), "{}", op.name());

        let signature = op.signature(span);
        assert_eq!(signature.span, span, "{}", op.name());
        assert_eq!(
            signature.param_modes.as_slice(),
            op.modes(),
            "{}",
            op.name()
        );
        assert_eq!(
            signature.param_names.len(),
            signature.params.len(),
            "{}",
            op.name()
        );
        assert_eq!(signature.params, expected_params, "{}", op.name());
        assert_eq!(signature.return_type, expected_return, "{}", op.name());
        assert_eq!(
            signature
                .param_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            expected_names,
            "{}",
            op.name()
        );
    }

    let targets: Vec<CallTarget> = EnvOp::ALL.into_iter().map(CallTarget::Env).collect();
    assert_eq!(targets.len(), 38);
    assert!(targets.contains(&CallTarget::Env(EnvOp::Count)));
    assert!(targets.contains(&CallTarget::Env(EnvOp::Args)));
}

#[test]
fn host_catalog_grants_are_disjoint_and_signatures_are_exact() {
    let env = BUNDLED_MODULES
        .iter()
        .find(|module| module.path == ["std", "env"])
        .expect("bundled std.env");
    assert_eq!(env.display_name, "std/env.yom");
    assert_eq!(env.source, include_str!("../../../../stdlib/std/env.yom"));
    assert_eq!(env.trusted_ops, ENV_TRUSTED_OPS);
    assert_eq!(env.trusted_ops, EnvOp::ENV.map(EnvOp::trusted));
    let fs = BUNDLED_MODULES
        .iter()
        .find(|m| m.path == ["std", "fs"])
        .unwrap();
    assert_eq!(fs.trusted_ops, EnvOp::FS.map(EnvOp::trusted));
    let json = BUNDLED_MODULES
        .iter()
        .find(|m| m.path == ["std", "json"])
        .unwrap();
    assert_eq!(json.trusted_ops, JSON_TRUSTED_OPS);
    let process = BUNDLED_MODULES
        .iter()
        .find(|m| m.path == ["std", "process"])
        .unwrap();
    assert_eq!(process.trusted_ops, EnvOp::PROCESS.map(EnvOp::trusted));
    for (name, wrong) in [
        ("std.process", fs.trusted_ops),
        ("std.io", process.trusted_ops),
        ("std.env", fs.trusted_ops),
        ("std.fs", env.trusted_ops),
        ("std.io", fs.trusted_ops),
        ("std.json", env.trusted_ops),
        ("std.math", json.trusted_ops),
    ] {
        assert!(!validate_env_trusted_grant(name, wrong, test_span()).is_empty());
    }
    for (module, source) in [
        ("std.process", process.source.replace("Termination", "int")),
        ("std.process", process.source.replace("buffer", "string")),
        (
            "std.env",
            env.source
                .replace("Result[Option[string]", "Result[Option[int]"),
        ),
        ("std.fs", fs.source.replace("void", "string")),
        ("std.fs", fs.source.replace("FileError", "EnvError")),
        ("std.json", json.source.replace("bool", "int")),
        ("std.json", json.source.replace("as_int", "as_number")),
        (
            "std.json",
            json.source
                .replace("pub fn serialize(value", "fn serialize(value"),
        ),
    ] {
        assert!(!validate_bundled_module(module, &parse_source(&source)).is_empty());
    }
}

#[test]
fn env_valid_sources_validate() {
    let diagnostics = env_diagnostics(&env_source(&VALID_ENV_FUNCTIONS));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    // Declaration order is not significant: the set is exact, the
    // spelling in the file is the fixture owner's choice.
    let reversed: Vec<&str> = VALID_ENV_FUNCTIONS.iter().rev().copied().collect();
    let diagnostics = env_diagnostics(&env_source(&reversed));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let parsed = parse_source(include_str!("../../../../stdlib/std/env.yom"));
    let diagnostics = validate_bundled_module("std.env", &parsed);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn env_signature_negatives_are_e2024() {
    let replaced = |index: usize, replacement: &'static str| {
        let mut functions = VALID_ENV_FUNCTIONS.to_vec();
        functions[index] = replacement;
        env_source(&functions)
    };
    let missing_at = VALID_ENV_FUNCTIONS[..4].to_vec();
    let missing_args = VALID_ENV_FUNCTIONS[1..].to_vec();
    let mut extra_private = VALID_ENV_FUNCTIONS.to_vec();
    extra_private.push("fn helper(a: int) -> int:\n    return a");
    let mut extra_public = VALID_ENV_FUNCTIONS.to_vec();
    extra_public.push("pub fn extra() -> int:\n    return 1");
    let mut extra_intrinsic_shadow = VALID_ENV_FUNCTIONS.to_vec();
    extra_intrinsic_shadow
        .push("fn __env_args() -> Result[Arguments, EnvError]:\n    return __env_args()");
    let mut duplicate_count = VALID_ENV_FUNCTIONS.to_vec();
    duplicate_count.push(VALID_ENV_FUNCTIONS[3]);

    let cases: Vec<(&str, String)> = vec![
        ("missing-at", env_source(&missing_at)),
        ("missing-args", env_source(&missing_args)),
        ("empty", env_source(&[])),
        ("extra-private", env_source(&extra_private)),
        ("extra-public", env_source(&extra_public)),
        (
            "extra-intrinsic-shadow",
            env_source(&extra_intrinsic_shadow),
        ),
        ("duplicate-count", env_source(&duplicate_count)),
        (
            "renamed-count",
            replaced(
                3,
                "pub fn total(args: Arguments) -> int:\n    return __env_count(args)",
            ),
        ),
        (
            "private-args",
            replaced(
                0,
                "fn args() -> Result[Arguments, EnvError]:\n    return __env_args()",
            ),
        ),
        (
            "reordered-result-payload",
            replaced(
                0,
                "pub fn args() -> Result[EnvError, Arguments]:\n    return __env_args()",
            ),
        ),
        (
            "retyped-args-success",
            replaced(
                0,
                "pub fn args() -> Result[int, EnvError]:\n    return __env_args()",
            ),
        ),
        (
            "wrong-args-error",
            replaced(
                0,
                "pub fn args() -> Result[Arguments, FileError]:\n    return __env_args()",
            ),
        ),
        (
            "retyped-empty-args",
            replaced(
                1,
                "pub fn empty_args() -> int:\n    return __env_empty_args()",
            ),
        ),
        (
            "retyped-append-return",
            replaced(
                2,
                "pub fn append(mut args: Arguments, take value: string) -> int:\n    \
                 __env_append(mut args, move value)\n    return 0",
            ),
        ),
        (
            "retyped-count-return",
            replaced(
                3,
                "pub fn count(args: Arguments) -> string:\n    return __env_count(args)",
            ),
        ),
        (
            "retyped-at-payload",
            replaced(
                4,
                "pub fn at(args: Arguments, index: int) -> Option[int]:\n    \
                 return __env_at(args, index)",
            ),
        ),
        (
            "append-value-name",
            replaced(
                2,
                "pub fn append(mut args: Arguments, take text: string):\n    \
                 __env_append(mut args, move text)",
            ),
        ),
        (
            "append-value-type",
            replaced(
                2,
                "pub fn append(mut args: Arguments, take value: int):\n    \
                 __env_append(mut args, move value)",
            ),
        ),
        (
            "append-args-read-mode",
            replaced(
                2,
                "pub fn append(args: Arguments, take value: string):\n    \
                 __env_append(mut args, move value)",
            ),
        ),
        (
            "append-value-mut-mode",
            replaced(
                2,
                "pub fn append(mut args: Arguments, mut value: string):\n    \
                 __env_append(mut args, mut value)",
            ),
        ),
        (
            "append-modes-swapped",
            replaced(
                2,
                "pub fn append(take args: Arguments, mut value: string):\n    \
                 __env_append(mut args, mut value)",
            ),
        ),
        (
            "append-wrong-owner",
            replaced(
                2,
                "pub fn append(mut args: ProcessOutput, take value: string):\n    \
                 __env_append(mut args, move value)",
            ),
        ),
        (
            "count-mut-mode",
            replaced(
                3,
                "pub fn count(mut args: Arguments) -> int:\n    return __env_count(mut args)",
            ),
        ),
        (
            "count-param-name",
            replaced(
                3,
                "pub fn count(list: Arguments) -> int:\n    return __env_count(list)",
            ),
        ),
        (
            "count-wrong-owner",
            replaced(
                3,
                "pub fn count(args: ProcessOutput) -> int:\n    return __env_count(args)",
            ),
        ),
        (
            "count-array-param",
            replaced(
                3,
                "pub fn count(args: [int; 2]) -> int:\n    return __env_count(args)",
            ),
        ),
        (
            "count-array-return",
            replaced(
                3,
                "pub fn count(args: Arguments) -> [int; 2]:\n    return __env_count(args)",
            ),
        ),
        (
            "count-extra-param",
            replaced(
                3,
                "pub fn count(args: Arguments, index: int) -> int:\n    \
                 return __env_count(args)",
            ),
        ),
        (
            "at-index-name",
            replaced(
                4,
                "pub fn at(args: Arguments, position: int) -> Option[string]:\n    \
                 return __env_at(args, position)",
            ),
        ),
        (
            "at-index-type",
            replaced(
                4,
                "pub fn at(args: Arguments, index: string) -> Option[string]:\n    \
                 return __env_at(args, index)",
            ),
        ),
        (
            "at-missing-param",
            replaced(
                4,
                "pub fn at(args: Arguments) -> Option[string]:\n    return __env_at(args, 0)",
            ),
        ),
        (
            "args-extra-param",
            replaced(
                0,
                "pub fn args(extra: int) -> Result[Arguments, EnvError]:\n    \
                 return __env_args()",
            ),
        ),
    ];
    for (label, source) in &cases {
        assert_env_rejected(label, source);
    }

    let source_for = |label: &str| {
        cases
            .iter()
            .find(|(name, _)| *name == label)
            .map(|(_, source)| source.clone())
            .expect("labelled case")
    };
    let diagnostics = env_diagnostics(&source_for("renamed-count"));
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E2024"
                && diagnostic
                    .message
                    .contains("pub fn count(args: Arguments) -> int")
        }),
        "{diagnostics:?}"
    );
    let diagnostics = env_diagnostics(&source_for("missing-at"));
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E2024"
                && diagnostic
                    .message
                    .contains("pub fn at(args: Arguments, index: int) -> Option[string]")
        }),
        "{diagnostics:?}"
    );
    let diagnostics = env_diagnostics(&source_for("duplicate-count"));
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E2024" && diagnostic.message.contains("duplicate")
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn env_shapes_are_not_relaxed_for_other_catalog_modules() {
    let parsed = parse_source(&env_source(&VALID_ENV_FUNCTIONS));
    let diagnostics = validate_bundled_module("std.math", &parsed);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E2024"),
        "{diagnostics:?}"
    );
}

#[test]
fn env_grant_validation_is_exact() {
    let span = test_span();
    let env_ops: Vec<TrustedPrivateOp> = EnvOp::ENV.into_iter().map(|op| op.trusted()).collect();
    assert!(
        validate_env_trusted_grant("std.env", &env_ops, span).is_empty(),
        "exact env grant: {:?}",
        validate_env_trusted_grant("std.env", &env_ops, span)
    );
    assert_eq!(env_ops.as_slice(), ENV_TRUSTED_OPS);
    // The grant is a capability set: order alone is not a defect.
    let mut reordered = env_ops.clone();
    reordered.reverse();
    assert!(validate_env_trusted_grant("std.env", &reordered, span).is_empty());

    let mut with_extra = env_ops.clone();
    with_extra.push(TrustedPrivateOp::WriteStdout);
    let mut with_duplicate = env_ops.clone();
    with_duplicate.push(TrustedPrivateOp::EnvArgs);
    let mut with_substitution = env_ops.clone();
    with_substitution[0] = TrustedPrivateOp::WriteStdout;
    for (label, grant) in [
        ("empty", Vec::new()),
        ("partial", env_ops[..4].to_vec()),
        ("extra", with_extra),
        ("duplicate", with_duplicate),
        ("substituted", with_substitution),
    ] {
        let diagnostics = validate_env_trusted_grant("std.env", &grant, span);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024" && diagnostic.message.contains("grant")
            }),
            "{label}: {diagnostics:?}"
        );
    }

    for (dotted, grant) in [
        ("std.math", vec![TrustedPrivateOp::EnvCount]),
        ("std.io", vec![TrustedPrivateOp::EnvArgs]),
    ] {
        let diagnostics = validate_env_trusted_grant(dotted, &grant, span);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024" && diagnostic.message.contains("grant")
            }),
            "{dotted}: {diagnostics:?}"
        );
    }
    let fs_ops: Vec<TrustedPrivateOp> = EnvOp::FS.into_iter().map(EnvOp::trusted).collect();
    let json_ops = JSON_TRUSTED_OPS.to_vec();
    assert!(validate_env_trusted_grant("std.json", &json_ops, span).is_empty());
    for wrong in [
        env_ops.clone(),
        fs_ops.clone(),
        vec![TrustedPrivateOp::ByteAt],
    ] {
        assert!(!validate_env_trusted_grant("std.json", &wrong, span).is_empty());
    }
    assert!(validate_env_trusted_grant("std.math", &[], span).is_empty());
    assert!(validate_env_trusted_grant("std.io", &[TrustedPrivateOp::ReadLine], span).is_empty());
}

#[test]
fn incorrect_env_grants_are_e2024_through_the_loader() {
    let entry = parse_source("import std.env\n\nfn main():\n    print(1)\n");
    let catalog: &[BundledModuleSource] = &[BundledModuleSource {
        path: &["std", "env"],
        display_name: "std/env.yom",
        source: include_str!("../../../../stdlib/std/env.yom"),
        trusted_ops: ENV_TRUSTED_OPS,
    }];
    let mut sources = SourceMap::new();
    let loaded = load_bundled_modules(&mut sources, &entry, catalog).expect("exact grant loads");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].dotted_path(), "std.env");

    for trusted_ops in [NO_TRUSTED_OPS, ONE_ENV_OP, ENV_PLUS_WRITE_OP] {
        let catalog: &[BundledModuleSource] = &[BundledModuleSource {
            path: &["std", "env"],
            display_name: "std/env.yom",
            source: include_str!("../../../../stdlib/std/env.yom"),
            trusted_ops,
        }];
        let mut sources = SourceMap::new();
        let errors =
            load_bundled_modules(&mut sources, &entry, catalog).expect_err("grant rejected");
        assert!(
            errors.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024" && diagnostic.message.contains("grant")
            }),
            "{errors:?}"
        );
    }

    let entry_math = parse_source("import std.math\n\nfn main():\n    print(1)\n");
    let catalog: &[BundledModuleSource] = &[BundledModuleSource {
        path: &["std", "math"],
        display_name: "std/math.yom",
        source: "pub fn f(a: int) -> int:\n    return a\n",
        trusted_ops: ONE_ENV_OP,
    }];
    let mut sources = SourceMap::new();
    let errors =
        load_bundled_modules(&mut sources, &entry_math, catalog).expect_err("grant rejected");
    assert!(
        errors.iter().any(|diagnostic| {
            diagnostic.code.as_str() == "E2024" && diagnostic.message.contains("grant")
        }),
        "{errors:?}"
    );
}

#[test]
fn env_import_resolves_in_the_bundled_catalog() {
    let entry = parse_source("import std.env\n\nfn main():\n    print(1)\n");
    let mut sources = SourceMap::new();
    let result = load_bundled_modules(&mut sources, &entry, BUNDLED_MODULES);
    let loaded = result.expect("bundled catalog loads std.env");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].dotted_path(), "std.env");
}
