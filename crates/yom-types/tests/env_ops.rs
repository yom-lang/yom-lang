//! ADR-029 type tests: the single `EnvOp` descriptor in
//! `yom-types` (spellings via the resolver trusted identities,
//! modes, canonical signatures), trusted `__env_*`/`__fs_*` calls
//! projected onto the ordinary function-call mode path,
//! contract-predicate exclusion direct and through wrappers, and
//! user-declaration shadowing of the trusted spellings.

use std::collections::{HashMap, HashSet};

use yom_ast::ParamMode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ResolveOutput, TrustedPrivateOp, resolve_module, resolve_module_with_trusted_ops,
};
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{
    CanonicalType, EnvOp, OsEnum, Primitive, TypeCheckResult, check_module,
    check_module_with_external_canonical,
};

const ALL_TRUSTED_OPS: [TrustedPrivateOp; 38] = [
    TrustedPrivateOp::EnvArgs,
    TrustedPrivateOp::EnvEmptyArgs,
    TrustedPrivateOp::EnvAppend,
    TrustedPrivateOp::EnvCount,
    TrustedPrivateOp::EnvAt,
    TrustedPrivateOp::EnvGet,
    TrustedPrivateOp::FsReadText,
    TrustedPrivateOp::FsWriteText,
    TrustedPrivateOp::JsonParse,
    TrustedPrivateOp::JsonSerialize,
    TrustedPrivateOp::JsonField,
    TrustedPrivateOp::JsonAt,
    TrustedPrivateOp::JsonAsString,
    TrustedPrivateOp::JsonAsInt,
    TrustedPrivateOp::JsonAsBool,
    TrustedPrivateOp::JsonIsNull,
    TrustedPrivateOp::ProcessRun,
    TrustedPrivateOp::ProcessStdout,
    TrustedPrivateOp::ProcessStderr,
    TrustedPrivateOp::ProcessStatus,
    TrustedPrivateOp::ProcessRunWithLimit,
    TrustedPrivateOp::ProcessRunStreamed,
    TrustedPrivateOp::ProcessSpawn,
    TrustedPrivateOp::ProcessPump,
    TrustedPrivateOp::ProcessStdoutChunk,
    TrustedPrivateOp::ProcessStderrChunk,
    TrustedPrivateOp::ProcessCloseStdin,
    TrustedPrivateOp::ProcessExited,
    TrustedPrivateOp::ProcessDone,
    TrustedPrivateOp::ProcessFinish,
    TrustedPrivateOp::ProcessCancel,
    TrustedPrivateOp::ProcessStdinClosed,
    TrustedPrivateOp::FsReadBytes,
    TrustedPrivateOp::FsWriteBytes,
    TrustedPrivateOp::BufferStore,
    TrustedPrivateOp::BufferReserve,
    TrustedPrivateOp::BufferAppendRange,
    TrustedPrivateOp::BufferCopyWithin,
];

fn parse_and_resolve_trusted(source: &str) -> (yom_ast::Module, ResolveOutput) {
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module_with_trusted_ops(&parsed.module, &ALL_TRUSTED_OPS);
    (parsed.module, resolved)
}

fn check(source: &str) -> (Vec<String>, TypeCheckResult) {
    let (module, resolved) = parse_and_resolve_trusted(source);
    assert!(
        resolved.diagnostics.is_empty(),
        "trusted resolution must be clean: {:?}",
        resolved.diagnostics
    );
    let checked = check_module(&module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

fn expect_clean(source: &str) -> TypeCheckResult {
    let (codes, checked) = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
    checked
}

fn expect_any_code(source: &str, expected: &str) {
    let (codes, _) = check(source);
    assert!(
        codes.iter().any(|code| code == expected),
        "expected {expected} in {codes:?}"
    );
}

fn expect_message(source: &str, code: &str, needle: &str) {
    let (_, checked) = check(source);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == code && d.message.contains(needle)),
        "expected {code} containing `{needle}` in {:?}",
        checked.diagnostics
    );
}

fn descriptor_span() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

#[test]
fn env_op_descriptor_table_is_exact_and_consistent() {
    let copied = EnvOp::Append;
    let reused = copied;
    assert_eq!(reused, EnvOp::Append, "EnvOp is Copy");

    assert_eq!(
        EnvOp::ALL,
        [
            EnvOp::Args,
            EnvOp::EmptyArgs,
            EnvOp::Append,
            EnvOp::Count,
            EnvOp::At,
            EnvOp::Get,
            EnvOp::ReadText,
            EnvOp::WriteText,
            EnvOp::JsonParse,
            EnvOp::JsonSerialize,
            EnvOp::JsonField,
            EnvOp::JsonAt,
            EnvOp::JsonAsString,
            EnvOp::JsonAsInt,
            EnvOp::JsonAsBool,
            EnvOp::JsonIsNull,
            EnvOp::ProcessRun,
            EnvOp::ProcessStdout,
            EnvOp::ProcessStderr,
            EnvOp::ProcessStatus,
            EnvOp::ProcessRunWithLimit,
            EnvOp::ProcessRunStreamed,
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
            EnvOp::ReadBytes,
            EnvOp::WriteBytes,
            EnvOp::BufferStore,
            EnvOp::BufferReserve,
            EnvOp::BufferAppendRange,
            EnvOp::BufferCopyWithin,
        ]
    );
    assert_eq!(
        EnvOp::ENV,
        [
            EnvOp::Args,
            EnvOp::EmptyArgs,
            EnvOp::Append,
            EnvOp::Count,
            EnvOp::At,
            EnvOp::Get,
        ],
        "ENV is the six std.env operations including Get"
    );
    assert_eq!(
        EnvOp::FS,
        [
            EnvOp::ReadText,
            EnvOp::WriteText,
            EnvOp::ReadBytes,
            EnvOp::WriteBytes
        ],
        "FS is the four std.fs operations"
    );
    assert_eq!(
        EnvOp::JSON,
        [
            EnvOp::JsonParse,
            EnvOp::JsonSerialize,
            EnvOp::JsonField,
            EnvOp::JsonAt,
            EnvOp::JsonAsString,
            EnvOp::JsonAsInt,
            EnvOp::JsonAsBool,
            EnvOp::JsonIsNull,
        ],
        "JSON is the eight std.json operations"
    );
    assert_eq!(
        EnvOp::PROCESS,
        [
            EnvOp::ProcessRun,
            EnvOp::ProcessStdout,
            EnvOp::ProcessStderr,
            EnvOp::ProcessStatus,
            EnvOp::ProcessRunWithLimit,
            EnvOp::ProcessRunStreamed,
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
        ],
        "PROCESS is the sixteen std.process operations"
    );
    let mut seen = HashSet::new();
    for op in EnvOp::ALL {
        assert!(seen.insert(op), "EnvOp is Hash/Eq");
    }

    let expected_names = [
        "__env_args",
        "__env_empty_args",
        "__env_append",
        "__env_count",
        "__env_at",
        "__env_get",
        "__fs_read_text",
        "__fs_write_text",
        "__json_parse",
        "__json_serialize",
        "__json_field",
        "__json_at",
        "__json_as_string",
        "__json_as_int",
        "__json_as_bool",
        "__json_is_null",
        "__process_run",
        "__process_stdout",
        "__process_stderr",
        "__process_status",
        "__process_run_with_limit",
        "__process_run_streamed",
        "__process_spawn",
        "__process_pump",
        "__process_stdout_chunk",
        "__process_stderr_chunk",
        "__process_close_stdin",
        "__process_exited",
        "__process_done",
        "__process_finish",
        "__process_cancel",
        "__process_stdin_closed",
        "__fs_read_bytes",
        "__fs_write_bytes",
        "__buffer_store",
        "__buffer_reserve",
        "__buffer_append_range",
        "__buffer_copy_within",
    ];
    let expected_public_names = [
        "args",
        "empty_args",
        "append",
        "count",
        "at",
        "get",
        "read_text",
        "write_text",
        "parse",
        "serialize",
        "field",
        "at",
        "as_string",
        "as_int",
        "as_bool",
        "is_null",
        "run",
        "stdout",
        "stderr",
        "status",
        "run_with_limit",
        "run_streamed",
        "spawn",
        "pump",
        "stdout_chunk",
        "stderr_chunk",
        "close_stdin",
        "exited",
        "done",
        "finish",
        "cancel",
        "stdin_closed",
        "read_bytes_with_limit",
        "write_bytes",
        "buffer_store",
        "buffer_reserve",
        "buffer_append_range",
        "buffer_copy_within",
    ];
    let expected_trusted = [
        TrustedPrivateOp::EnvArgs,
        TrustedPrivateOp::EnvEmptyArgs,
        TrustedPrivateOp::EnvAppend,
        TrustedPrivateOp::EnvCount,
        TrustedPrivateOp::EnvAt,
        TrustedPrivateOp::EnvGet,
        TrustedPrivateOp::FsReadText,
        TrustedPrivateOp::FsWriteText,
        TrustedPrivateOp::JsonParse,
        TrustedPrivateOp::JsonSerialize,
        TrustedPrivateOp::JsonField,
        TrustedPrivateOp::JsonAt,
        TrustedPrivateOp::JsonAsString,
        TrustedPrivateOp::JsonAsInt,
        TrustedPrivateOp::JsonAsBool,
        TrustedPrivateOp::JsonIsNull,
        TrustedPrivateOp::ProcessRun,
        TrustedPrivateOp::ProcessStdout,
        TrustedPrivateOp::ProcessStderr,
        TrustedPrivateOp::ProcessStatus,
        TrustedPrivateOp::ProcessRunWithLimit,
        TrustedPrivateOp::ProcessRunStreamed,
        TrustedPrivateOp::ProcessSpawn,
        TrustedPrivateOp::ProcessPump,
        TrustedPrivateOp::ProcessStdoutChunk,
        TrustedPrivateOp::ProcessStderrChunk,
        TrustedPrivateOp::ProcessCloseStdin,
        TrustedPrivateOp::ProcessExited,
        TrustedPrivateOp::ProcessDone,
        TrustedPrivateOp::ProcessFinish,
        TrustedPrivateOp::ProcessCancel,
        TrustedPrivateOp::ProcessStdinClosed,
        TrustedPrivateOp::FsReadBytes,
        TrustedPrivateOp::FsWriteBytes,
        TrustedPrivateOp::BufferStore,
        TrustedPrivateOp::BufferReserve,
        TrustedPrivateOp::BufferAppendRange,
        TrustedPrivateOp::BufferCopyWithin,
    ];
    for (((op, name), trusted), public) in EnvOp::ALL
        .into_iter()
        .zip(expected_names)
        .zip(expected_trusted)
        .zip(expected_public_names)
    {
        assert_eq!(op.trusted().name(), name, "spelling for {op:?}");
        assert_eq!(op.trusted(), trusted, "trusted identity for {op:?}");
        assert_eq!(op.name(), public, "public wrapper name for {op:?}");
        assert_eq!(
            name.strip_prefix("__env_")
                .or_else(|| name.strip_prefix("__").filter(|n| n.starts_with("buffer_")))
                .or_else(|| (name == "__fs_read_bytes").then_some("read_bytes_with_limit"))
                .or_else(|| name.strip_prefix("__fs_"))
                .or_else(|| name.strip_prefix("__json_"))
                .or_else(|| name.strip_prefix("__process_"))
                .unwrap(),
            public,
            "one spelling source for {op:?}"
        );
    }

    assert_eq!(EnvOp::Args.modes(), &[] as &[ParamMode]);
    assert_eq!(EnvOp::EmptyArgs.modes(), &[] as &[ParamMode]);
    assert_eq!(EnvOp::Append.modes(), &[ParamMode::Mut, ParamMode::Take]);
    assert_eq!(EnvOp::Count.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::At.modes(), &[ParamMode::Read, ParamMode::Read]);
    assert_eq!(EnvOp::Get.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ReadText.modes(), &[ParamMode::Read]);
    assert_eq!(
        EnvOp::WriteText.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );
    // Every JSON operation is all-read (ADR-030).
    assert_eq!(EnvOp::JsonParse.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::JsonSerialize.modes(), &[ParamMode::Read]);
    assert_eq!(
        EnvOp::JsonField.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );
    assert_eq!(EnvOp::JsonAt.modes(), &[ParamMode::Read, ParamMode::Read]);
    assert_eq!(EnvOp::JsonAsString.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::JsonAsInt.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::JsonAsBool.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::JsonIsNull.modes(), &[ParamMode::Read]);
    // The ADR-029 process operations are all-read.
    assert_eq!(
        EnvOp::ProcessRun.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );
    assert_eq!(EnvOp::ProcessStdout.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessStderr.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessStatus.modes(), &[ParamMode::Read]);
    assert_eq!(
        EnvOp::ProcessRunWithLimit.modes(),
        &[ParamMode::Read, ParamMode::Read, ParamMode::Read]
    );
    assert_eq!(
        EnvOp::ProcessRunStreamed.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );
    // ADR-031 child operations: mutating operations take `mut
    // child`; spawn and the read-only queries are all-read.
    assert_eq!(
        EnvOp::ProcessSpawn.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );
    assert_eq!(
        EnvOp::ProcessPump.modes(),
        &[
            ParamMode::Mut,
            ParamMode::Read,
            ParamMode::Read,
            ParamMode::Read
        ]
    );
    assert_eq!(EnvOp::ProcessStdoutChunk.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessStderrChunk.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessCloseStdin.modes(), &[ParamMode::Mut]);
    assert_eq!(EnvOp::ProcessExited.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessDone.modes(), &[ParamMode::Read]);
    assert_eq!(EnvOp::ProcessFinish.modes(), &[ParamMode::Mut]);
    assert_eq!(EnvOp::ProcessCancel.modes(), &[ParamMode::Mut]);
    assert_eq!(EnvOp::ProcessStdinClosed.modes(), &[ParamMode::Read]);

    let span = descriptor_span();
    for op in EnvOp::ALL {
        let signature = op.signature(span);
        assert_eq!(signature.span, span, "{op:?} signature span");
        assert_eq!(
            signature.param_modes.as_slice(),
            op.modes(),
            "{op:?} signature modes come from the one descriptor"
        );
        assert_eq!(
            signature.params.len(),
            op.modes().len(),
            "{op:?} parameter count matches modes"
        );
        assert_eq!(
            signature.param_names.len(),
            op.modes().len(),
            "{op:?} parameter names match modes"
        );
    }

    let args = EnvOp::Args.signature(span);
    assert!(args.params.is_empty() && args.param_names.is_empty());
    assert_eq!(
        args.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        )
    );

    let empty = EnvOp::EmptyArgs.signature(span);
    assert!(empty.params.is_empty() && empty.param_names.is_empty());
    assert_eq!(empty.return_type, CanonicalType::Arguments);

    let append = EnvOp::Append.signature(span);
    assert_eq!(
        append.params,
        [
            CanonicalType::Arguments,
            CanonicalType::Primitive(Primitive::String),
        ]
    );
    assert_eq!(append.param_names, ["args", "value"]);
    assert_eq!(append.param_modes, [ParamMode::Mut, ParamMode::Take]);
    assert_eq!(
        append.return_type,
        CanonicalType::Primitive(Primitive::Void)
    );

    let count = EnvOp::Count.signature(span);
    assert_eq!(count.params, [CanonicalType::Arguments]);
    assert_eq!(count.param_names, ["args"]);
    assert_eq!(count.return_type, CanonicalType::Primitive(Primitive::Int));

    let at = EnvOp::At.signature(span);
    assert_eq!(
        at.params,
        [
            CanonicalType::Arguments,
            CanonicalType::Primitive(Primitive::Int),
        ]
    );
    assert_eq!(at.param_names, ["args", "index"]);
    assert_eq!(
        at.return_type,
        CanonicalType::Option(Box::new(CanonicalType::Primitive(Primitive::String)))
    );

    let get = EnvOp::Get.signature(span);
    assert_eq!(get.params, [CanonicalType::Primitive(Primitive::String)]);
    assert_eq!(get.param_names, ["name"]);
    assert_eq!(get.param_modes, [ParamMode::Read]);
    assert_eq!(
        get.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                Primitive::String
            )))),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ),
        "Get returns exactly Result[Option[string], EnvError]"
    );

    let read = EnvOp::ReadText.signature(span);
    assert_eq!(read.params, [CanonicalType::Primitive(Primitive::String)]);
    assert_eq!(read.param_names, ["path"]);
    assert_eq!(read.param_modes, [ParamMode::Read]);
    assert_eq!(
        read.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ),
        "ReadText returns exactly Result[string, FileError]"
    );

    let write = EnvOp::WriteText.signature(span);
    assert_eq!(
        write.params,
        [
            CanonicalType::Primitive(Primitive::String),
            CanonicalType::Primitive(Primitive::String),
        ]
    );
    assert_eq!(write.param_names, ["path", "text"]);
    assert_eq!(write.param_modes, [ParamMode::Read, ParamMode::Read]);
    assert_eq!(
        write.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Void)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ),
        "WriteText returns exactly Result[void, FileError]"
    );

    // The eight JSON signatures are exact (ADR-030, D-A4-3).
    let json_err = || Box::new(CanonicalType::JsonError);
    let parse = EnvOp::JsonParse.signature(span);
    assert_eq!(parse.params, [CanonicalType::Primitive(Primitive::String)]);
    assert_eq!(parse.param_names, ["text"]);
    assert_eq!(parse.param_modes, [ParamMode::Read]);
    assert_eq!(
        parse.return_type,
        CanonicalType::Result(Box::new(CanonicalType::JsonValue), json_err())
    );

    let serialize = EnvOp::JsonSerialize.signature(span);
    assert_eq!(serialize.params, [CanonicalType::JsonValue]);
    assert_eq!(serialize.param_names, ["value"]);
    assert_eq!(
        serialize.return_type,
        CanonicalType::Primitive(Primitive::String)
    );

    let field = EnvOp::JsonField.signature(span);
    assert_eq!(
        field.params,
        [
            CanonicalType::JsonValue,
            CanonicalType::Primitive(Primitive::String),
        ]
    );
    assert_eq!(field.param_names, ["value", "key"]);
    assert_eq!(field.param_modes, [ParamMode::Read, ParamMode::Read]);
    assert_eq!(
        field.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
            json_err(),
        )
    );

    let json_at = EnvOp::JsonAt.signature(span);
    assert_eq!(
        json_at.params,
        [
            CanonicalType::JsonValue,
            CanonicalType::Primitive(Primitive::Int),
        ]
    );
    assert_eq!(json_at.param_names, ["value", "index"]);
    assert_eq!(
        json_at.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
            json_err(),
        )
    );

    for (op, expected) in [
        (
            EnvOp::JsonAsString,
            CanonicalType::Primitive(Primitive::String),
        ),
        (EnvOp::JsonAsInt, CanonicalType::Primitive(Primitive::Int)),
        (EnvOp::JsonAsBool, CanonicalType::Primitive(Primitive::Bool)),
    ] {
        let signature = op.signature(span);
        assert_eq!(signature.params, [CanonicalType::JsonValue], "{op:?}");
        assert_eq!(signature.param_names, ["value"], "{op:?}");
        assert_eq!(signature.param_modes, [ParamMode::Read], "{op:?}");
        assert_eq!(
            signature.return_type,
            CanonicalType::Result(Box::new(expected), json_err()),
            "{op:?}"
        );
    }

    let is_null = EnvOp::JsonIsNull.signature(span);
    assert_eq!(is_null.params, [CanonicalType::JsonValue]);
    assert_eq!(is_null.param_names, ["value"]);
    assert_eq!(
        is_null.return_type,
        CanonicalType::Primitive(Primitive::Bool)
    );

    // The six ADR-029 process signatures are exact (process-host).
    let run = EnvOp::ProcessRun.signature(span);
    assert_eq!(
        run.params,
        [
            CanonicalType::Primitive(Primitive::String),
            CanonicalType::Arguments,
        ]
    );
    assert_eq!(run.param_names, ["executable", "args"]);
    assert_eq!(run.param_modes, [ParamMode::Read, ParamMode::Read]);
    assert_eq!(
        run.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::ProcessOutput),
            Box::new(CanonicalType::Os(OsEnum::ProcessError)),
        ),
        "ProcessRun returns exactly Result[ProcessOutput, ProcessError]"
    );

    for op in [EnvOp::ProcessStdout, EnvOp::ProcessStderr] {
        let signature = op.signature(span);
        assert_eq!(signature.params, [CanonicalType::ProcessOutput], "{op:?}");
        assert_eq!(signature.param_names, ["output"], "{op:?}");
        assert_eq!(signature.param_modes, [ParamMode::Read], "{op:?}");
        assert_eq!(
            signature.return_type,
            CanonicalType::Primitive(Primitive::Buffer),
            "{op:?} returns an independent buffer copy"
        );
    }

    let status = EnvOp::ProcessStatus.signature(span);
    assert_eq!(status.params, [CanonicalType::ProcessOutput]);
    assert_eq!(status.param_names, ["output"]);
    assert_eq!(status.param_modes, [ParamMode::Read]);
    assert_eq!(
        status.return_type,
        CanonicalType::Os(OsEnum::Termination),
        "ProcessStatus returns exactly Termination"
    );

    let limited = EnvOp::ProcessRunWithLimit.signature(span);
    assert_eq!(
        limited.params,
        [
            CanonicalType::Primitive(Primitive::String),
            CanonicalType::Arguments,
            CanonicalType::Primitive(Primitive::Int),
        ]
    );
    assert_eq!(limited.param_names, ["executable", "args", "max_bytes"]);
    assert_eq!(
        limited.param_modes,
        [ParamMode::Read, ParamMode::Read, ParamMode::Read]
    );
    assert_eq!(limited.return_type, run.return_type.clone());

    let streamed = EnvOp::ProcessRunStreamed.signature(span);
    assert_eq!(streamed.params, run.params.clone());
    assert_eq!(streamed.param_names, run.param_names.clone());
    assert_eq!(streamed.param_modes, run.param_modes.clone());
    assert_eq!(streamed.return_type, run.return_type);

    // The ten ADR-031 child signatures are exact, in descriptor
    // order after `run_streamed`.
    let process_error = CanonicalType::Os(OsEnum::ProcessError);
    let spawn = EnvOp::ProcessSpawn.signature(span);
    assert_eq!(
        spawn.params,
        [
            CanonicalType::Primitive(Primitive::String),
            CanonicalType::Arguments,
        ]
    );
    assert_eq!(spawn.param_names, ["executable", "args"]);
    assert_eq!(spawn.param_modes, [ParamMode::Read, ParamMode::Read]);
    assert_eq!(
        spawn.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Child),
            Box::new(process_error.clone())
        ),
        "ProcessSpawn returns exactly Result[Child, ProcessError]"
    );

    let pump = EnvOp::ProcessPump.signature(span);
    assert_eq!(
        pump.params,
        [
            CanonicalType::Child,
            CanonicalType::Primitive(Primitive::Buffer),
            CanonicalType::Primitive(Primitive::Int),
            CanonicalType::Primitive(Primitive::Int),
        ]
    );
    assert_eq!(pump.param_names, ["child", "input", "offset", "timeout_ms"]);
    assert_eq!(
        pump.param_modes,
        [
            ParamMode::Mut,
            ParamMode::Read,
            ParamMode::Read,
            ParamMode::Read
        ]
    );
    assert_eq!(
        pump.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Int)),
            Box::new(process_error.clone()),
        ),
        "ProcessPump returns exactly Result[int, ProcessError]"
    );

    for op in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk] {
        let signature = op.signature(span);
        assert_eq!(signature.params, [CanonicalType::Child], "{op:?}");
        assert_eq!(signature.param_names, ["child"], "{op:?}");
        assert_eq!(signature.param_modes, [ParamMode::Read], "{op:?}");
        assert_eq!(
            signature.return_type,
            CanonicalType::Primitive(Primitive::Buffer),
            "{op:?} returns an independent buffer copy"
        );
    }

    let close_stdin = EnvOp::ProcessCloseStdin.signature(span);
    assert_eq!(close_stdin.params, [CanonicalType::Child]);
    assert_eq!(close_stdin.param_names, ["child"]);
    assert_eq!(close_stdin.param_modes, [ParamMode::Mut]);
    assert_eq!(
        close_stdin.return_type,
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Void)),
            Box::new(process_error.clone()),
        ),
        "ProcessCloseStdin returns exactly Result[void, ProcessError]"
    );

    for op in [
        EnvOp::ProcessExited,
        EnvOp::ProcessDone,
        EnvOp::ProcessStdinClosed,
    ] {
        let signature = op.signature(span);
        assert_eq!(signature.params, [CanonicalType::Child], "{op:?}");
        assert_eq!(signature.param_names, ["child"], "{op:?}");
        assert_eq!(signature.param_modes, [ParamMode::Read], "{op:?}");
        assert_eq!(
            signature.return_type,
            CanonicalType::Primitive(Primitive::Bool),
            "{op:?} returns bool"
        );
    }

    for op in [EnvOp::ProcessFinish, EnvOp::ProcessCancel] {
        let signature = op.signature(span);
        assert_eq!(signature.params, [CanonicalType::Child], "{op:?}");
        assert_eq!(signature.param_names, ["child"], "{op:?}");
        assert_eq!(signature.param_modes, [ParamMode::Mut], "{op:?}");
        assert_eq!(
            signature.return_type,
            CanonicalType::Result(
                Box::new(CanonicalType::Os(OsEnum::Termination)),
                Box::new(process_error.clone()),
            ),
            "{op:?} returns exactly Result[Termination, ProcessError]"
        );
    }
}

#[test]
fn trusted_env_calls_check_clean_through_exact_wrapper_modes() {
    // The fixture shape: each wrapper forwards the descriptor modes
    // verbatim — `mut` forwarded from a `mut` parameter, `move`
    // forwarded from a `take` parameter, reads for count/at.
    let checked = expect_clean(concat!(
        "fn args() -> Result[Arguments, EnvError]:\n",
        "    return __env_args()\n",
        "fn empty_args() -> Arguments:\n",
        "    return __env_empty_args()\n",
        "fn append(mut args: Arguments, take value: string):\n",
        "    __env_append(mut args, move value)\n",
        "fn count(args: Arguments) -> int:\n",
        "    return __env_count(args)\n",
        "fn at(args: Arguments, index: int) -> Option[string]:\n",
        "    return __env_at(args, index)\n",
        "fn get(name: string) -> Result[Option[string], EnvError]:\n",
        "    return __env_get(name)\n",
        "fn read_text(path: string) -> Result[string, FileError]:\n",
        "    return __fs_read_text(path)\n",
        "fn write_text(path: string, text: string) -> Result[void, FileError]:\n",
        "    return __fs_write_text(path, text)\n",
        "fn main() -> int:\n",
        "    var args = __env_empty_args()\n",
        "    let value = \"x\"\n",
        "    __env_append(mut args, move value)\n",
        "    let first = __env_at(args, 0)\n",
        "    let setting = __env_get(\"NAME\")\n",
        "    let contents = __fs_read_text(\"settings.txt\")\n",
        "    let saved = __fs_write_text(\"settings.txt\", \"x\")\n",
        "    return __env_count(args)\n",
    ));

    // The materialized return specializations are the canonical
    // ones, shared with annotations of the same shape.
    let result = checked
        .info
        .enum_by_name("Result[Arguments, EnvError]")
        .expect("Result[Arguments, EnvError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Arguments),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ))
    );
    assert!(!result.copyable, "Result[Arguments, EnvError] is non-Copy");

    let option = checked
        .info
        .enum_by_name("Option[string]")
        .expect("Option[string] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::Primitive(
            Primitive::String
        ))))
    );
    assert!(!option.copyable, "Option[string] is non-Copy");

    // The three new nested canonical shapes are exactly the
    // reviewed transport shapes, and share one specialization with
    // the same annotation spelled in a wrapper.
    let get_result = checked
        .info
        .enum_by_name("Result[Option[string], EnvError]")
        .expect("Result[Option[string], EnvError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(get_result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                Primitive::String
            )))),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ))
    );
    assert!(
        !get_result.copyable,
        "an Option[string] payload is non-Copy"
    );

    let read_result = checked
        .info
        .enum_by_name("Result[string, FileError]")
        .expect("Result[string, FileError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(read_result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ))
    );
    assert!(!read_result.copyable, "a string payload is non-Copy");

    let write_result = checked
        .info
        .enum_by_name("Result[void, FileError]")
        .expect("Result[void, FileError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(write_result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Void)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ))
    );
}

#[test]
fn env_append_mode_errors_match_ordinary_calls() {
    // A plain read cannot feed the `mut` parameter.
    expect_message(
        concat!(
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    let value = \"x\"\n",
            "    __env_append(args, move value)\n",
            "    return 0\n",
        ),
        "E2010",
        "requires a `mut` argument",
    );
    // A plain read cannot feed the `take` parameter.
    expect_message(
        concat!(
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    let value = \"x\"\n",
            "    __env_append(mut args, value)\n",
            "    return 0\n",
        ),
        "E2010",
        "requires a `move` argument",
    );
    // A `mut` synthesized value is not a binding.
    expect_any_code(
        concat!(
            "fn f() -> int:\n",
            "    let value = \"x\"\n",
            "    __env_append(mut __env_empty_args(), move value)\n",
            "    return 0\n",
        ),
        "E2010",
    );
    // A `move` argument must name a binding directly.
    expect_any_code(
        concat!(
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    let value = \"x\"\n",
            "    __env_append(mut args, move clone(value))\n",
            "    return 0\n",
        ),
        "E2001",
    );
    // `mut` requires a mutable binding (`E2004`), including when a
    // read parameter is forwarded into the wrapper's `mut` slot.
    expect_any_code(
        concat!(
            "fn f() -> int:\n",
            "    let args = __env_empty_args()\n",
            "    let value = \"x\"\n",
            "    __env_append(mut args, move value)\n",
            "    return 0\n",
        ),
        "E2004",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments, take value: string):\n",
            "    __env_append(mut args, move value)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2004",
    );
    // `move` requires an owned binding: a read parameter cannot be
    // consumed into the `take` slot (`E2001`).
    expect_any_code(
        concat!(
            "fn f(value: string) -> int:\n",
            "    var args = __env_empty_args()\n",
            "    __env_append(mut args, move value)\n",
            "    return 0\n",
        ),
        "E2001",
    );
}

#[test]
fn env_read_parameter_mode_and_arity_errors_are_e2010() {
    // Explicit modifiers on read parameters are rejected.
    expect_message(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    return __env_count(mut args)\n",
        ),
        "E2010",
        "ordinary read parameter",
    );
    expect_any_code(
        concat!(
            "fn f(take args: Arguments) -> int:\n",
            "    return __env_count(move args)\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> Option[string]:\n",
            "    return __env_at(mut args, 0)\n",
        ),
        "E2010",
    );
    // Arity is the descriptor's, for every operation.
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    return __env_count()\n",
        ),
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let snapshot = __env_args(1)\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> Option[string]:\n",
            "    return __env_at(args)\n",
        ),
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let args = __env_empty_args(1)\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    let value = \"x\"\n",
            "    __env_append(mut args)\n",
            "    return 0\n",
        ),
        "E2010",
    );
}

#[test]
fn env_argument_type_errors_are_e2005_including_wrong_owner() {
    expect_any_code("fn f() -> int:\n    return __env_count(1)\n", "E2005");
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> Option[string]:\n",
            "    return __env_at(args, \"x\")\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    let n = 1\n",
            "    __env_append(mut args, move n)\n",
            "    return 0\n",
        ),
        "E2005",
    );
    // The other sealed owner never substitutes for `Arguments`.
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> int:\n",
            "    return __env_count(output)\n",
        ),
        "E2005",
    );
}

#[test]
fn get_and_fs_mode_arity_and_type_errors_are_e2010_and_e2005() {
    // Every new parameter is a plain read: explicit modifiers are
    // rejected exactly as for `count`/`at`.
    expect_message(
        concat!(
            "fn f(name: string) -> int:\n",
            "    let value = __env_get(mut name)\n",
            "    return 0\n",
        ),
        "E2010",
        "ordinary read parameter",
    );
    expect_any_code(
        concat!(
            "fn f(path: string) -> int:\n",
            "    let value = __fs_read_text(move path)\n",
            "    return 0\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(path: string, text: string) -> int:\n",
            "    let saved = __fs_write_text(path, mut text)\n",
            "    return 0\n",
        ),
        "E2010",
    );
    // Arity is each descriptor's.
    expect_any_code(
        "fn main():\n    let value = __env_get()\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let value = __env_get(\"a\", \"b\")\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let text = __fs_read_text()\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        "fn main():\n    let saved = __fs_write_text(\"only\")\n    print(1)\n",
        "E2010",
    );
    // Argument types are the descriptor's string parameters.
    expect_any_code(
        "fn main():\n    let value = __env_get(1)\n    print(1)\n",
        "E2005",
    );
    expect_any_code(
        "fn main():\n    let text = __fs_read_text(1)\n    print(1)\n",
        "E2005",
    );
    expect_any_code(
        "fn main():\n    let saved = __fs_write_text(\"p\", 1)\n    print(1)\n",
        "E2005",
    );
    expect_any_code(
        "fn main():\n    let saved = __fs_write_text(1, \"t\")\n    print(1)\n",
        "E2005",
    );
}

#[test]
fn get_and_fs_return_shapes_are_exact() {
    // Only the descriptor's exact result shape checks against the
    // intrinsic call; every near miss is an ordinary E2005.
    expect_any_code(
        concat!(
            "fn get(name: string) -> Option[string]:\n",
            "    return __env_get(name)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn get(name: string) -> Result[string, EnvError]:\n",
            "    return __env_get(name)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn get(name: string) -> Result[Option[string], FileError]:\n",
            "    return __env_get(name)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn read_text(path: string) -> Result[Option[string], FileError]:\n",
            "    return __fs_read_text(path)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn read_text(path: string) -> Result[string, EnvError]:\n",
            "    return __fs_read_text(path)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn write_text(path: string, text: string) -> Result[string, FileError]:\n",
            "    return __fs_write_text(path, text)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn write_text(path: string, text: string) -> Result[void, EnvError]:\n",
            "    return __fs_write_text(path, text)\n",
            "fn main():\n    print(1)\n",
        ),
        "E2005",
    );
}

#[test]
fn new_canonical_transport_shapes_materialize_exactly_and_hash() {
    let source = concat!(
        "fn get(name: string) -> Result[Option[string], EnvError]:\n",
        "    return Result.Err(EnvError.Io)\n",
        "fn read_text(path: string) -> Result[string, FileError]:\n",
        "    return Result.Err(FileError.NotFound)\n",
        "fn write_text(path: string, text: string) -> Result[void, FileError]:\n",
        "    return Result.Err(FileError.Io)\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let (module, resolved) = parse_and_resolve_trusted(source);
    let span = descriptor_span();
    let get_shape = CanonicalType::Result(
        Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
            Primitive::String,
        )))),
        Box::new(CanonicalType::Os(OsEnum::EnvError)),
    );
    let read_shape = CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::String)),
        Box::new(CanonicalType::Os(OsEnum::FileError)),
    );
    let write_shape = CanonicalType::Result(
        Box::new(CanonicalType::Primitive(Primitive::Void)),
        Box::new(CanonicalType::Os(OsEnum::FileError)),
    );
    // CanonicalType is Hash: the exact transport shapes form a set
    // keyed by identity, and near misses are not members of it.
    let mut shapes = HashSet::new();
    for shape in [&get_shape, &read_shape, &write_shape] {
        assert!(shapes.insert(shape.clone()), "each shape is distinct");
    }
    assert_eq!(shapes.len(), 3);
    for near_miss in [
        CanonicalType::Result(
            Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                Primitive::String,
            )))),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::Int)),
            Box::new(CanonicalType::Os(OsEnum::FileError)),
        ),
        CanonicalType::Option(Box::new(CanonicalType::Primitive(Primitive::String))),
        CanonicalType::Result(
            Box::new(CanonicalType::Primitive(Primitive::String)),
            Box::new(CanonicalType::Os(OsEnum::EnvError)),
        ),
    ] {
        assert!(!shapes.contains(&near_miss), "{near_miss:?} is no shape");
    }

    let materialize: Vec<(CanonicalType, SourceSpan)> = [get_shape, read_shape, write_shape]
        .into_iter()
        .map(|canonical| (canonical, span))
        .collect();
    let checked = check_module_with_external_canonical(
        &module,
        &resolved.resolution,
        &HashMap::new(),
        &materialize,
    );
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    for (name, expected) in [
        (
            "Result[Option[string], EnvError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                    Primitive::String,
                )))),
                Box::new(CanonicalType::Os(OsEnum::EnvError)),
            ),
        ),
        (
            "Result[string, FileError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::String)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
        (
            "Result[void, FileError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Void)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
    ] {
        let infos: Vec<_> = checked
            .info
            .enums()
            .iter()
            .filter(|info| info.name == name)
            .collect();
        assert_eq!(infos.len(), 1, "one specialization for {name}");
        assert_eq!(
            checked
                .info
                .canonical_type_of(yom_types::Type::Enum(infos[0].symbol)),
            Some(expected),
            "canonical round-trip for {name}"
        );
    }
}

#[test]
fn get_and_fs_calls_are_excluded_from_contract_predicates() {
    // Direct intrinsics in requires/ensures are impure (E2013),
    // inside `old(...)` they are capture violations (E2019), and in
    // a resource invariant they are E2020.
    for (params, expr) in [
        ("name: string", "__env_get(name)"),
        ("path: string", "__fs_read_text(path)"),
        ("path: string, text: string", "__fs_write_text(path, text)"),
    ] {
        expect_any_code(
            &format!("fn f({params}):\n    requires {expr}\n    print(1)\n"),
            "E2013",
        );
        expect_any_code(
            &format!("fn f({params}):\n    ensures {expr}\n    print(1)\n"),
            "E2013",
        );
        expect_any_code(
            &format!("fn f({params}):\n    ensures old({expr})\n    print(1)\n"),
            "E2019",
        );
    }
    expect_any_code(
        concat!(
            "resource Batch:\n",
            "    path: string\n",
            "    text: string\n",
            "    invariant __fs_write_text(self.path, self.text)\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(1)\n",
        ),
        "E2020",
    );
    expect_any_code(
        concat!(
            "resource Batch:\n",
            "    name: string\n",
            "    invariant __env_get(self.name)\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(1)\n",
        ),
        "E2020",
    );
    // Through an ordinary wrapper the call is still not a checked
    // predicate helper, so the wrapper call itself is impure there.
    expect_any_code(
        concat!(
            "fn read_text(path: string) -> Result[string, FileError]:\n",
            "    return __fs_read_text(path)\n",
            "fn f(path: string):\n",
            "    requires read_text(path)\n",
            "    print(1)\n",
        ),
        "E2013",
    );
    expect_any_code(
        concat!(
            "fn has_setting(name: string) -> bool:\n",
            "    let value = __env_get(name)\n",
            "    return true\n",
            "fn f(name: string):\n",
            "    requires has_setting(name)\n",
            "    print(1)\n",
        ),
        "E2013",
    );
}

#[path = "../../yom-driver/tests/fixtures/os_env/contracts.rs"]
mod contracts;

#[test]
fn env_calls_are_excluded_from_contract_predicates() {
    contracts::exclusions("__env_", expect_any_code);
    // Through an ordinary wrapper the call is still not a checked
    // predicate helper, so the wrapper call itself is impure there.
    expect_any_code(
        concat!(
            "fn has_args(args: Arguments) -> bool:\n",
            "    return __env_count(args) == 0\n",
            "fn f(args: Arguments) -> int:\n",
            "    requires has_args(args)\n",
            "    return 0\n",
        ),
        "E2013",
    );
}

#[test]
fn env_append_nested_read_of_held_list_conflicts_e2021() {
    // The string operand is computed by an ordinary nested call
    // that reads the very list held by the outer `mut` argument:
    // a conflicting access on a live exclusive operand.
    expect_any_code(
        concat!(
            "fn text_of(args: Arguments) -> string:\n",
            "    return \"x\"\n",
            "fn f() -> int:\n",
            "    var args = __env_empty_args()\n",
            "    __env_append(mut args, text_of(args))\n",
            "    return 0\n",
        ),
        "E2021",
    );
}

#[test]
fn user_declarations_shadow_env_spellings() {
    // Module functions with the trusted spellings keep their own
    // signatures and ordinary call checking, even under capability:
    // the `int` calls below would be type errors as intrinsics.
    expect_clean(concat!(
        "fn __env_count(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__env_count(41))\n",
    ));
    expect_clean(concat!(
        "fn __env_append(args: int, value: int):\n",
        "    print(args)\n",
        "fn main():\n",
        "    __env_append(1, 2)\n",
    ));
    // The get/fs spellings shadow identically: as intrinsics the
    // `int` arguments below would be E2005 type errors.
    expect_clean(concat!(
        "fn __fs_read_text(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __env_get(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__fs_read_text(41))\n",
        "    print(__env_get(41))\n",
    ));
    expect_clean(concat!(
        "fn __fs_write_text(value: int):\n",
        "    print(value)\n",
        "fn main():\n",
        "    __fs_write_text(1)\n",
    ));
    // A local binding shadows identically.
    expect_clean(concat!(
        "fn main():\n",
        "    let __env_count = 3\n",
        "    print(__env_count)\n",
    ));
}

#[test]
fn without_capability_env_spellings_are_not_granted() {
    let source = concat!(
        "fn f(args: Arguments) -> int:\n",
        "    return __env_count(args)\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2002"),
        "ungranted __env_count is an ordinary undefined name: {:?}",
        resolved.diagnostics
    );
}

#[test]
fn without_capability_get_and_fs_spellings_are_not_granted() {
    let source = concat!(
        "fn f(name: string, path: string, text: string) -> int:\n",
        "    let value = __env_get(name)\n",
        "    let contents = __fs_read_text(path)\n",
        "    let saved = __fs_write_text(path, text)\n",
        "    return 0\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    let undefined = resolved
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 3,
        "ungranted get/fs spellings are ordinary undefined names: {:?}",
        resolved.diagnostics
    );
}

#[test]
fn trusted_json_calls_check_clean_through_exact_wrapper_shapes() {
    let checked = expect_clean(concat!(
        "fn parse(text: string) -> Result[JsonValue, JsonError]:\n",
        "    return __json_parse(text)\n",
        "fn serialize(value: JsonValue) -> string:\n",
        "    return __json_serialize(value)\n",
        "fn field(value: JsonValue, key: string) -> Result[Option[JsonValue], JsonError]:\n",
        "    return __json_field(value, key)\n",
        "fn at(value: JsonValue, index: int) -> Result[Option[JsonValue], JsonError]:\n",
        "    return __json_at(value, index)\n",
        "fn as_string(value: JsonValue) -> Result[string, JsonError]:\n",
        "    return __json_as_string(value)\n",
        "fn as_int(value: JsonValue) -> Result[int, JsonError]:\n",
        "    return __json_as_int(value)\n",
        "fn as_bool(value: JsonValue) -> Result[bool, JsonError]:\n",
        "    return __json_as_bool(value)\n",
        "fn is_null(value: JsonValue) -> bool:\n",
        "    return __json_is_null(value)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    // The materialized specializations share identity with the same
    // annotations and carry the exact canonical JSON shapes.
    for (name, expected) in [
        (
            "Result[JsonValue, JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::JsonValue),
                Box::new(CanonicalType::JsonError),
            ),
        ),
        (
            "Result[Option[JsonValue], JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
                Box::new(CanonicalType::JsonError),
            ),
        ),
        (
            "Result[string, JsonError]",
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::String)),
                Box::new(CanonicalType::JsonError),
            ),
        ),
    ] {
        let info = checked
            .info
            .enum_by_name(name)
            .unwrap_or_else(|| panic!("{name} specialization"));
        assert_eq!(
            checked
                .info
                .canonical_type_of(yom_types::Type::Enum(info.symbol)),
            Some(expected),
            "canonical shape for {name}"
        );
        assert!(!info.copyable, "{name} carries JsonValue/string");
    }
    let option = checked
        .info
        .enum_by_name("Option[JsonValue]")
        .expect("Option[JsonValue] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::JsonValue)))
    );
    assert!(!option.copyable, "Option[JsonValue] is non-Copy");
}

#[test]
fn json_read_parameter_mode_arity_and_type_errors_are_exact() {
    // Explicit modifiers on the all-read JSON parameters are E2010.
    expect_message(
        concat!(
            "fn f(text: string) -> int:\n",
            "    let value = __json_parse(mut text)\n",
            "    return 0\n",
        ),
        "E2010",
        "ordinary read parameter",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> int:\n",
            "    let text = __json_serialize(move value)\n",
            "    return 0\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(take value: JsonValue) -> bool:\n",
            "    return __json_is_null(move value) == false\n",
        ),
        "E2010",
    );
    // Arity is each descriptor's.
    expect_any_code(
        "fn main():\n    let value = __json_parse()\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> Result[Option[JsonValue], JsonError]:\n",
            "    return __json_field(value)\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> bool:\n",
            "    let flag = __json_is_null(value, value)\n",
            "    return flag\n",
        ),
        "E2010",
    );
    // Argument types are the descriptors': wrong owner and wrong
    // scalar kinds are E2005.
    expect_any_code(
        "fn main():\n    let value = __json_parse(1)\n    print(1)\n",
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> string:\n",
            "    return __json_serialize(args)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> Result[Option[JsonValue], JsonError]:\n",
            "    return __json_field(value, 1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(value: JsonValue) -> Result[Option[JsonValue], JsonError]:\n",
            "    return __json_at(value, \"x\")\n",
        ),
        "E2005",
    );
    // Return shapes are exact: near misses are E2005.
    expect_any_code(
        concat!(
            "fn parse(text: string) -> JsonValue:\n",
            "    return __json_parse(text)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn field(value: JsonValue, key: string) -> Result[JsonValue, JsonError]:\n",
            "    return __json_field(value, key)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
    );
}

#[test]
fn json_calls_are_excluded_from_contract_predicates() {
    for (params, expr) in [
        ("text: string", "__json_parse(text)"),
        ("value: JsonValue", "__json_serialize(value)"),
        ("value: JsonValue", "__json_is_null(value)"),
        ("value: JsonValue, key: string", "__json_field(value, key)"),
        ("value: JsonValue", "__json_as_int(value)"),
    ] {
        expect_any_code(
            &format!("fn f({params}):\n    requires {expr}\n    print(1)\n"),
            "E2013",
        );
        expect_any_code(
            &format!("fn f({params}):\n    ensures old({expr})\n    print(1)\n"),
            "E2019",
        );
    }
    // Through an ordinary wrapper the call is still not a checked
    // predicate helper.
    expect_any_code(
        concat!(
            "fn is_null(value: JsonValue) -> bool:\n",
            "    return __json_is_null(value)\n",
            "fn f(value: JsonValue) -> int:\n",
            "    requires is_null(value)\n",
            "    return 0\n",
        ),
        "E2013",
    );
}

#[test]
fn user_declarations_shadow_json_spellings() {
    expect_clean(concat!(
        "fn __json_parse(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __json_is_null(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__json_parse(41))\n",
        "    print(__json_is_null(41))\n",
    ));
    expect_clean(concat!(
        "fn __json_field(value: int, key: int):\n",
        "    print(value)\n",
        "fn main():\n",
        "    __json_field(1, 2)\n",
    ));
    expect_clean(concat!(
        "fn main():\n",
        "    let __json_serialize = 3\n",
        "    print(__json_serialize)\n",
    ));
}

#[test]
fn without_capability_json_spellings_are_not_granted() {
    // Resolution alone is what this test measures; plain int
    // arguments keep the missing grant the only resolution problem.
    let source = concat!(
        "fn f(v: int) -> int:\n",
        "    let a = __json_parse(v)\n",
        "    let b = __json_serialize(v)\n",
        "    let c = __json_field(v, v)\n",
        "    let d = __json_at(v, v)\n",
        "    let e = __json_as_string(v)\n",
        "    let g = __json_as_int(v)\n",
        "    let h = __json_as_bool(v)\n",
        "    let i = __json_is_null(v)\n",
        "    return v\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    let undefined = resolved
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 8,
        "eight ungranted json uses are eight E2002s: {:?}",
        resolved.diagnostics
    );
}

#[test]
fn trusted_process_calls_check_clean_through_exact_wrapper_shapes() {
    let checked = expect_clean(concat!(
        "fn run(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]:\n",
        "    return __process_run(executable, args)\n",
        "fn stdout(output: ProcessOutput) -> buffer:\n",
        "    return __process_stdout(output)\n",
        "fn stderr(output: ProcessOutput) -> buffer:\n",
        "    return __process_stderr(output)\n",
        "fn status(output: ProcessOutput) -> Termination:\n",
        "    return __process_status(output)\n",
        "fn run_with_limit(executable: string, args: Arguments, max_bytes: int) -> Result[ProcessOutput, ProcessError]:\n",
        "    return __process_run_with_limit(executable, args, max_bytes)\n",
        "fn run_streamed(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]:\n",
        "    return __process_run_streamed(executable, args)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    // The materialized specializations share identity with the same
    // annotations and carry the exact canonical process shapes.
    let result = checked
        .info
        .enum_by_name("Result[ProcessOutput, ProcessError]")
        .expect("Result[ProcessOutput, ProcessError] specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(result.symbol)),
        Some(CanonicalType::Result(
            Box::new(CanonicalType::ProcessOutput),
            Box::new(CanonicalType::Os(OsEnum::ProcessError)),
        ))
    );
    assert!(
        !result.copyable,
        "Result[ProcessOutput, ProcessError] carries the sealed owner"
    );
    let termination = checked
        .info
        .enum_by_name("Termination")
        .expect("Termination specialization");
    assert_eq!(
        checked
            .info
            .canonical_type_of(yom_types::Type::Enum(termination.symbol)),
        Some(CanonicalType::Os(OsEnum::Termination))
    );
    assert!(termination.copyable, "Termination is Copy");
}

#[test]
fn process_read_parameter_mode_arity_and_type_errors_are_exact() {
    // Explicit modifiers on the all-read process parameters are E2010.
    expect_message(
        concat!(
            "fn f(executable: string, args: Arguments) -> int:\n",
            "    let value = __process_run(mut executable, args)\n",
            "    return 0\n",
        ),
        "E2010",
        "ordinary read parameter",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> int:\n",
            "    let bytes = __process_stdout(move output)\n",
            "    return 0\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(take output: ProcessOutput) -> Termination:\n",
            "    return __process_status(move output)\n",
        ),
        "E2010",
    );
    // The `max_bytes` third argument is an ordinary read too.
    expect_message(
        concat!(
            "fn f(executable: string, args: Arguments, max_bytes: int) -> int:\n",
            "    let value = __process_run_with_limit(executable, args, mut max_bytes)\n",
            "    return 0\n",
        ),
        "E2010",
        "ordinary read parameter",
    );
    // Arity is each descriptor's.
    expect_any_code(
        "fn main():\n    let value = __process_run(\"/bin/true\")\n    print(1)\n",
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput, extra: int) -> buffer:\n",
            "    return __process_stderr(output, extra)\n",
        ),
        "E2010",
    );
    // Missing the limit, and an extra streamed argument, are arity.
    expect_any_code(
        concat!(
            "fn f(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]:\n",
            "    return __process_run_with_limit(executable, args)\n",
        ),
        "E2010",
    );
    expect_any_code(
        concat!(
            "fn f(executable: string, args: Arguments, extra: int) -> Result[ProcessOutput, ProcessError]:\n",
            "    return __process_run_streamed(executable, args, extra)\n",
        ),
        "E2010",
    );
    // Argument types are the descriptors': swapped sealed owners
    // and wrong scalar kinds are E2005.
    expect_any_code(
        "fn main():\n    let value = __process_run(1, 2)\n    print(1)\n",
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(output: ProcessOutput) -> Result[ProcessOutput, ProcessError]:\n",
            "    return __process_run(\"x\", output)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> buffer:\n",
            "    return __process_stdout(args)\n",
        ),
        "E2005",
    );
    // The limit must be `int`, never a string or a sealed owner.
    expect_any_code(
        concat!(
            "fn f(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]:\n",
            "    return __process_run_with_limit(executable, args, \"lots\")\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn f(executable: string, args: Arguments, output: ProcessOutput) -> Result[ProcessOutput, ProcessError]:\n",
            "    return __process_run_with_limit(executable, args, output)\n",
        ),
        "E2005",
    );
    // Return shapes are exact: near misses are E2005.
    expect_any_code(
        concat!(
            "fn run(executable: string, args: Arguments) -> ProcessOutput:\n",
            "    return __process_run(executable, args)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
    );
    expect_any_code(
        concat!(
            "fn status(output: ProcessOutput) -> int:\n",
            "    return __process_status(output)\n",
            "fn main():\n",
            "    print(1)\n",
        ),
        "E2005",
    );
}

#[test]
fn process_calls_are_excluded_from_contract_predicates() {
    for (params, expr) in [
        (
            "executable: string, args: Arguments",
            "__process_run(executable, args)",
        ),
        ("output: ProcessOutput", "__process_stdout(output)"),
        ("output: ProcessOutput", "__process_stderr(output)"),
        ("output: ProcessOutput", "__process_status(output)"),
        (
            "executable: string, args: Arguments, max_bytes: int",
            "__process_run_with_limit(executable, args, max_bytes)",
        ),
        (
            "executable: string, args: Arguments",
            "__process_run_streamed(executable, args)",
        ),
    ] {
        expect_any_code(
            &format!("fn f({params}):\n    requires {expr}\n    print(1)\n"),
            "E2013",
        );
        expect_any_code(
            &format!("fn f({params}):\n    ensures old({expr})\n    print(1)\n"),
            "E2019",
        );
    }
    // Through an ordinary wrapper the call is still not a checked
    // predicate helper.
    expect_any_code(
        concat!(
            "fn status(output: ProcessOutput) -> Termination:\n",
            "    return __process_status(output)\n",
            "fn f(output: ProcessOutput):\n",
            "    requires status(output)\n",
            "    print(1)\n",
        ),
        "E2013",
    );
}

#[test]
fn user_declarations_shadow_process_spellings() {
    expect_clean(concat!(
        "fn __process_run(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __process_stdout(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__process_run(41))\n",
        "    print(__process_stdout(41))\n",
    ));
    expect_clean(concat!(
        "fn __process_status(value: int):\n",
        "    print(value)\n",
        "fn main():\n",
        "    __process_status(1)\n",
    ));
    expect_clean(concat!(
        "fn __process_run_with_limit(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __process_run_streamed(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__process_run_with_limit(41))\n",
        "    print(__process_run_streamed(41))\n",
    ));
    expect_clean(concat!(
        "fn main():\n",
        "    let __process_stderr = 3\n",
        "    print(__process_stderr)\n",
    ));
}

#[test]
fn without_capability_process_spellings_are_not_granted() {
    // Resolution alone is what this test measures; plain int
    // arguments keep the missing grant the only resolution problem.
    let source = concat!(
        "fn f(v: int) -> int:\n",
        "    let a = __process_run(v, v)\n",
        "    let b = __process_stdout(v)\n",
        "    let c = __process_stderr(v)\n",
        "    let d = __process_status(v)\n",
        "    let e = __process_run_with_limit(v, v, v)\n",
        "    let f = __process_run_streamed(v, v)\n",
        "    return v\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    let undefined = resolved
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 6,
        "six ungranted process uses are six E2002s: {:?}",
        resolved.diagnostics
    );
}

#[test]
fn process_child_calls_are_excluded_from_contract_predicates() {
    // ADR-031: no child operation is pure, so none may appear in a
    // contract predicate directly (E2013) or inside `old(...)`
    // (E2019), exactly like the ADR-029 process operations.
    for (params, expr) in [
        (
            "executable: string, args: Arguments",
            "__process_spawn(executable, args)",
        ),
        (
            "mut child: Child, input: buffer, offset: int, timeout_ms: int",
            "__process_pump(mut child, input, offset, timeout_ms)",
        ),
        ("child: Child", "__process_stdout_chunk(child)"),
        ("child: Child", "__process_stderr_chunk(child)"),
        ("mut child: Child", "__process_close_stdin(mut child)"),
        ("child: Child", "__process_exited(child)"),
        ("child: Child", "__process_done(child)"),
        ("mut child: Child", "__process_finish(mut child)"),
        ("mut child: Child", "__process_cancel(mut child)"),
        ("child: Child", "__process_stdin_closed(child)"),
    ] {
        expect_any_code(
            &format!("fn f({params}):\n    requires {expr}\n    print(1)\n"),
            "E2013",
        );
        expect_any_code(
            &format!("fn f({params}):\n    ensures old({expr})\n    print(1)\n"),
            "E2019",
        );
    }
    // Through an ordinary wrapper the call is still not a checked
    // predicate helper.
    expect_any_code(
        concat!(
            "fn done(child: Child) -> bool:\n",
            "    return __process_done(child)\n",
            "fn f(child: Child):\n",
            "    requires done(child)\n",
            "    print(1)\n",
        ),
        "E2013",
    );
}

#[test]
fn trusted_process_child_calls_check_clean_through_exact_wrapper_modes() {
    // The fixture shape: each wrapper forwards the descriptor
    // modes verbatim — `mut child` for pump/close_stdin/finish/
    // cancel, plain reads for spawn and the queries.
    expect_clean(concat!(
        "fn spawn(executable: string, args: Arguments) -> Result[Child, ProcessError]:\n",
        "    return __process_spawn(executable, args)\n",
        "fn pump(mut child: Child, input: buffer, offset: int, timeout_ms: int) -> Result[int, ProcessError]:\n",
        "    return __process_pump(mut child, input, offset, timeout_ms)\n",
        "fn stdout_chunk(child: Child) -> buffer:\n",
        "    return __process_stdout_chunk(child)\n",
        "fn stderr_chunk(child: Child) -> buffer:\n",
        "    return __process_stderr_chunk(child)\n",
        "fn close_stdin(mut child: Child) -> Result[void, ProcessError]:\n",
        "    return __process_close_stdin(mut child)\n",
        "fn exited(child: Child) -> bool:\n",
        "    return __process_exited(child)\n",
        "fn done(child: Child) -> bool:\n",
        "    return __process_done(child)\n",
        "fn finish(mut child: Child) -> Result[Termination, ProcessError]:\n",
        "    return __process_finish(mut child)\n",
        "fn cancel(mut child: Child) -> Result[Termination, ProcessError]:\n",
        "    return __process_cancel(mut child)\n",
        "fn stdin_closed(child: Child) -> bool:\n",
        "    return __process_stdin_closed(child)\n",
        "fn main():\n",
        "    print(1)\n",
    ));
}

#[test]
fn without_capability_process_child_spellings_are_not_granted() {
    let source = concat!(
        "fn f(v: int) -> int:\n",
        "    let a = __process_spawn(v, v)\n",
        "    let b = __process_pump(v, v, v, v)\n",
        "    let c = __process_stdout_chunk(v)\n",
        "    let d = __process_stderr_chunk(v)\n",
        "    let e = __process_close_stdin(v)\n",
        "    let f = __process_exited(v)\n",
        "    let g = __process_done(v)\n",
        "    let h = __process_finish(v)\n",
        "    let i = __process_cancel(v)\n",
        "    let j = __process_stdin_closed(v)\n",
        "    return v\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    let undefined = resolved
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 10,
        "ten ungranted child uses are ten E2002s: {:?}",
        resolved.diagnostics
    );
}
