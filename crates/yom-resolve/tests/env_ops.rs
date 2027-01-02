//! ADR-029 resolver tests: the six `__env_*` trusted private
//! operations and the two `__fs_*` operations bind as builtin
//! symbols only under an explicit capability for the trusted
//! `std.env`/`std.fs` source, one shared symbol per operation, and
//! only after ordinary lexical lookup — so an ungranted module sees
//! an ordinary undefined name and a user declaration of the same
//! spelling always keeps its own meaning.

use yom_ast::Module;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ResolveOutput, SymbolKind, TrustedPrivateOp, resolve_module, resolve_module_with_trusted_ops,
};
use yom_source::{SourceFile, SourceId, SourceSpan};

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

fn parse_source(source: &str) -> Module {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    assert!(
        lexed.diagnostics.is_empty(),
        "lex diagnostics: {:?}",
        lexed.diagnostics
    );
    let parsed = parse(&lexed.tokens);
    assert!(
        parsed.diagnostics.is_empty(),
        "parse diagnostics: {:?}",
        parsed.diagnostics
    );
    parsed.module
}

fn resolve_trusted(source: &str, ops: &[TrustedPrivateOp]) -> ResolveOutput {
    let module = parse_source(source);
    resolve_module_with_trusted_ops(&module, ops)
}

fn spans_of(source: &str, needle: &str) -> Vec<SourceSpan> {
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some(index) = source[offset..].find(needle) {
        let start = offset + index;
        let end = start + needle.len();
        let is_boundary =
            |byte: Option<u8>| !matches!(byte, Some(b) if b.is_ascii_alphanumeric() || b == b'_');
        let before = if start == 0 {
            None
        } else {
            Some(source.as_bytes()[start - 1])
        };
        let after = source.as_bytes().get(end).copied();
        offset = end;
        if is_boundary(before) && is_boundary(after) {
            spans.push(
                SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid span"),
            );
        }
    }
    spans
}

fn codes(output: &ResolveOutput) -> Vec<String> {
    output
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

#[test]
fn env_trusted_op_spellings_are_exact() {
    assert_eq!(TrustedPrivateOp::EnvArgs.name(), "__env_args");
    assert_eq!(TrustedPrivateOp::EnvEmptyArgs.name(), "__env_empty_args");
    assert_eq!(TrustedPrivateOp::EnvAppend.name(), "__env_append");
    assert_eq!(TrustedPrivateOp::EnvCount.name(), "__env_count");
    assert_eq!(TrustedPrivateOp::EnvAt.name(), "__env_at");
    assert_eq!(TrustedPrivateOp::EnvGet.name(), "__env_get");
    assert_eq!(TrustedPrivateOp::FsReadText.name(), "__fs_read_text");
    assert_eq!(TrustedPrivateOp::FsWriteText.name(), "__fs_write_text");
    assert_eq!(TrustedPrivateOp::JsonParse.name(), "__json_parse");
    assert_eq!(TrustedPrivateOp::JsonSerialize.name(), "__json_serialize");
    assert_eq!(TrustedPrivateOp::JsonField.name(), "__json_field");
    assert_eq!(TrustedPrivateOp::JsonAt.name(), "__json_at");
    assert_eq!(TrustedPrivateOp::JsonAsString.name(), "__json_as_string");
    assert_eq!(TrustedPrivateOp::JsonAsInt.name(), "__json_as_int");
    assert_eq!(TrustedPrivateOp::JsonAsBool.name(), "__json_as_bool");
    assert_eq!(TrustedPrivateOp::JsonIsNull.name(), "__json_is_null");
    assert_eq!(TrustedPrivateOp::ProcessRun.name(), "__process_run");
    assert_eq!(TrustedPrivateOp::ProcessStdout.name(), "__process_stdout");
    assert_eq!(TrustedPrivateOp::ProcessStderr.name(), "__process_stderr");
    assert_eq!(TrustedPrivateOp::ProcessStatus.name(), "__process_status");
    assert_eq!(
        TrustedPrivateOp::ProcessRunWithLimit.name(),
        "__process_run_with_limit"
    );
    assert_eq!(
        TrustedPrivateOp::ProcessRunStreamed.name(),
        "__process_run_streamed"
    );
    assert_eq!(TrustedPrivateOp::ProcessSpawn.name(), "__process_spawn");
    assert_eq!(TrustedPrivateOp::ProcessPump.name(), "__process_pump");
    assert_eq!(
        TrustedPrivateOp::ProcessStdoutChunk.name(),
        "__process_stdout_chunk"
    );
    assert_eq!(
        TrustedPrivateOp::ProcessStderrChunk.name(),
        "__process_stderr_chunk"
    );
    assert_eq!(
        TrustedPrivateOp::ProcessCloseStdin.name(),
        "__process_close_stdin"
    );
    assert_eq!(TrustedPrivateOp::ProcessExited.name(), "__process_exited");
    assert_eq!(TrustedPrivateOp::ProcessDone.name(), "__process_done");
    assert_eq!(TrustedPrivateOp::ProcessFinish.name(), "__process_finish");
    assert_eq!(TrustedPrivateOp::ProcessCancel.name(), "__process_cancel");
    assert_eq!(
        TrustedPrivateOp::ProcessStdinClosed.name(),
        "__process_stdin_closed"
    );
}

#[test]
fn env_ops_bind_as_shared_builtins_only_with_capability() {
    let source = concat!(
        "fn probe() -> int:\n",
        "    var args = __env_empty_args()\n",
        "    let snapshot = __env_args()\n",
        "    let value = \"x\"\n",
        "    __env_append(mut args, move value)\n",
        "    let n = __env_count(args)\n",
        "    let first = __env_at(args, 0)\n",
        "    let again = __env_count(args)\n",
        "    return n\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "granted env ops resolve cleanly: {:?}",
        output.diagnostics
    );

    for name in ["__env_args", "__env_empty_args", "__env_append", "__env_at"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 1, "{name}");
        let symbol = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} use must record a symbol"));
        assert_eq!(
            output.resolution.symbols().get(symbol).map(|s| s.kind),
            Some(SymbolKind::Builtin),
            "{name} binds as a builtin under capability"
        );
    }

    // Repeated uses of one operation share one builtin symbol.
    let count_spans = spans_of(source, "__env_count");
    assert_eq!(count_spans.len(), 2);
    let first_symbol = output
        .resolution
        .symbol_at(count_spans[0])
        .expect("first count use");
    assert_eq!(
        output.resolution.symbol_at(count_spans[1]),
        Some(first_symbol)
    );
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(first_symbol)
            .map(|s| s.kind),
        Some(SymbolKind::Builtin)
    );

    // Without any capability every env spelling is an ordinary
    // undefined name: no path or spelling confers the operation.
    let module = parse_source(source);
    let ungranted = resolve_module(&module);
    let ungranted_codes = codes(&ungranted);
    let undefined = ungranted_codes
        .iter()
        .filter(|code| code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 6,
        "six ungranted env uses are six E2002s: {ungranted_codes:?}"
    );
    assert_eq!(
        ungranted
            .resolution
            .symbol_at(spans_of(source, "__env_at")[0]),
        None
    );
}

#[test]
fn partial_capability_binds_only_the_granted_op() {
    let source = concat!(
        "fn probe(args: int) -> int:\n",
        "    let n = __env_count(args)\n",
        "    let first = __env_at(args, 0)\n",
        "    return n\n",
    );
    let output = resolve_trusted(source, &[TrustedPrivateOp::EnvCount]);
    assert_eq!(
        codes(&output),
        vec!["E2002".to_owned()],
        "only the ungranted `__env_at` is undefined: {:?}",
        output.diagnostics
    );
    let count_symbol = output
        .resolution
        .symbol_at(spans_of(source, "__env_count")[0])
        .expect("granted count use");
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(count_symbol)
            .map(|s| s.kind),
        Some(SymbolKind::Builtin)
    );
    assert_eq!(
        output.resolution.symbol_at(spans_of(source, "__env_at")[0]),
        None
    );
}

#[test]
fn user_declarations_shadow_env_ops_even_with_capability() {
    // A module function with the trusted spelling keeps its ordinary
    // function meaning; the capability never rebinds its uses.
    let source = concat!(
        "fn __env_count(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__env_count(41))\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "the user declaration shadows cleanly: {:?}",
        output.diagnostics
    );
    let spans = spans_of(source, "__env_count");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("user function declaration");
    assert_eq!(
        output.resolution.symbols().get(decl).map(|s| s.kind),
        Some(SymbolKind::Function),
        "the declaration is the user's function, not a builtin"
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));

    // A local binding of the same spelling shadows identically.
    let source = concat!(
        "fn main():\n",
        "    let __env_count = 3\n",
        "    print(__env_count)\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "__env_count");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("local declaration");
    assert_eq!(
        output.resolution.symbols().get(decl).map(|s| s.kind),
        Some(SymbolKind::Local)
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
}

#[test]
fn get_and_fs_ops_bind_as_shared_builtins_only_with_capability() {
    let source = concat!(
        "fn probe(name: int) -> int:\n",
        "    let value = __env_get(\"NAME\")\n",
        "    let text = __fs_read_text(\"settings.txt\")\n",
        "    let saved = __fs_write_text(\"settings.txt\", \"x\")\n",
        "    let again = __env_get(\"NAME\")\n",
        "    return name\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "granted get/fs ops resolve cleanly: {:?}",
        output.diagnostics
    );
    for name in ["__fs_read_text", "__fs_write_text"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 1, "{name}");
        let symbol = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} use must record a symbol"));
        assert_eq!(
            output.resolution.symbols().get(symbol).map(|s| s.kind),
            Some(SymbolKind::Builtin),
            "{name} binds as a builtin under capability"
        );
    }
    // Repeated uses of `__env_get` share one builtin symbol.
    let get_spans = spans_of(source, "__env_get");
    assert_eq!(get_spans.len(), 2);
    let first_symbol = output
        .resolution
        .symbol_at(get_spans[0])
        .expect("first get use");
    assert_eq!(
        output.resolution.symbol_at(get_spans[1]),
        Some(first_symbol)
    );
    assert_eq!(
        output
            .resolution
            .symbols()
            .get(first_symbol)
            .map(|s| s.kind),
        Some(SymbolKind::Builtin)
    );

    // Without any capability every new spelling is an ordinary
    // undefined name: no path or spelling confers the operation.
    let module = parse_source(source);
    let ungranted = resolve_module(&module);
    let ungranted_codes = codes(&ungranted);
    let undefined = ungranted_codes
        .iter()
        .filter(|code| code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined, 4,
        "four ungranted get/fs uses are four E2002s: {ungranted_codes:?}"
    );
    assert_eq!(
        ungranted
            .resolution
            .symbol_at(spans_of(source, "__fs_read_text")[0]),
        None
    );

    // A partial capability binds only the granted operation: `std.env`
    // may hold `__env_get` without either filesystem operation.
    let output = resolve_trusted(source, &[TrustedPrivateOp::EnvGet]);
    assert_eq!(
        codes(&output),
        vec!["E2002".to_owned(), "E2002".to_owned()],
        "only the ungranted fs ops are undefined: {:?}",
        output.diagnostics
    );
    assert_eq!(
        output
            .resolution
            .symbol_at(spans_of(source, "__fs_write_text")[0]),
        None
    );
}

#[test]
fn user_declarations_shadow_get_and_fs_ops_even_with_capability() {
    let source = concat!(
        "fn __fs_read_text(path: int) -> int:\n",
        "    return path + 1\n",
        "fn __env_get(name: int) -> int:\n",
        "    return name + 1\n",
        "fn main():\n",
        "    print(__fs_read_text(41))\n",
        "    print(__env_get(41))\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "the user declarations shadow cleanly: {:?}",
        output.diagnostics
    );
    for name in ["__fs_read_text", "__env_get"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 2, "{name}");
        let decl = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} user declaration"));
        assert_eq!(
            output.resolution.symbols().get(decl).map(|s| s.kind),
            Some(SymbolKind::Function),
            "{name} is the user's function, not a builtin"
        );
        assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
    }
}

#[test]
fn json_ops_bind_as_shared_builtins_only_with_capability() {
    let source = concat!(
        "fn probe(v: int) -> int:\n",
        "    let a = __json_parse(v)\n",
        "    let b = __json_serialize(v)\n",
        "    let c = __json_field(v, v)\n",
        "    let d = __json_at(v, v)\n",
        "    let e = __json_as_string(v)\n",
        "    let g = __json_as_int(v)\n",
        "    let h = __json_as_bool(v)\n",
        "    let i = __json_is_null(v)\n",
        "    let again = __json_parse(v)\n",
        "    return v\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "granted json ops resolve cleanly: {:?}",
        output.diagnostics
    );
    for name in [
        "__json_serialize",
        "__json_field",
        "__json_at",
        "__json_as_string",
        "__json_as_int",
        "__json_as_bool",
        "__json_is_null",
    ] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 1, "{name}");
        let symbol = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} use must record a symbol"));
        assert_eq!(
            output.resolution.symbols().get(symbol).map(|s| s.kind),
            Some(SymbolKind::Builtin),
            "{name} binds as a builtin under capability"
        );
    }
    // Repeated uses of one operation share one builtin symbol.
    let parse_spans = spans_of(source, "__json_parse");
    assert_eq!(parse_spans.len(), 2);
    let first_symbol = output
        .resolution
        .symbol_at(parse_spans[0])
        .expect("first parse use");
    assert_eq!(
        output.resolution.symbol_at(parse_spans[1]),
        Some(first_symbol)
    );

    // Without any capability every json spelling is an ordinary
    // undefined name.
    let module = parse_source(source);
    let ungranted = resolve_module(&module);
    let undefined = codes(&ungranted)
        .iter()
        .filter(|code| code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined,
        9,
        "nine ungranted json uses are nine E2002s: {:?}",
        codes(&ungranted)
    );
    assert_eq!(
        ungranted
            .resolution
            .symbol_at(spans_of(source, "__json_parse")[0]),
        None
    );

    // A partial capability binds only the granted operation.
    let output = resolve_trusted(source, &[TrustedPrivateOp::JsonParse]);
    assert_eq!(
        codes(&output).len(),
        7,
        "only the granted parse op binds: {:?}",
        output.diagnostics
    );
    assert!(
        output
            .resolution
            .symbol_at(spans_of(source, "__json_parse")[0])
            .is_some()
    );
    assert_eq!(
        output
            .resolution
            .symbol_at(spans_of(source, "__json_is_null")[0]),
        None
    );
}

#[test]
fn user_declarations_shadow_json_ops_even_with_capability() {
    let source = concat!(
        "fn __json_parse(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __json_is_null(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__json_parse(41))\n",
        "    print(__json_is_null(41))\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "the user declarations shadow cleanly: {:?}",
        output.diagnostics
    );
    for name in ["__json_parse", "__json_is_null"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 2, "{name}");
        let decl = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} user declaration"));
        assert_eq!(
            output.resolution.symbols().get(decl).map(|s| s.kind),
            Some(SymbolKind::Function),
            "{name} is the user's function, not a builtin"
        );
        assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
    }

    // A local binding of the same spelling shadows identically.
    let source = concat!(
        "fn main():\n",
        "    let __json_serialize = 3\n",
        "    print(__json_serialize)\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "__json_serialize");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("local declaration");
    assert_eq!(
        output.resolution.symbols().get(decl).map(|s| s.kind),
        Some(SymbolKind::Local)
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
}

#[test]
fn process_ops_bind_as_shared_builtins_only_with_capability() {
    let source = concat!(
        "fn probe(v: int) -> int:\n",
        "    let a = __process_run(v, v)\n",
        "    let b = __process_stdout(v)\n",
        "    let c = __process_stderr(v)\n",
        "    let d = __process_status(v)\n",
        "    let e = __process_run_with_limit(v, v, v)\n",
        "    let f = __process_run_streamed(v, v)\n",
        "    let again = __process_run(v, v)\n",
        "    return v\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "granted process ops resolve cleanly: {:?}",
        output.diagnostics
    );
    for name in [
        "__process_stdout",
        "__process_stderr",
        "__process_status",
        "__process_run_with_limit",
        "__process_run_streamed",
    ] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 1, "{name}");
        let symbol = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} use must record a symbol"));
        assert_eq!(
            output.resolution.symbols().get(symbol).map(|s| s.kind),
            Some(SymbolKind::Builtin),
            "{name} binds as a builtin under capability"
        );
    }
    // Repeated uses of one operation share one builtin symbol.
    let run_spans = spans_of(source, "__process_run");
    assert_eq!(run_spans.len(), 2);
    let first_symbol = output
        .resolution
        .symbol_at(run_spans[0])
        .expect("first run use");
    assert_eq!(
        output.resolution.symbol_at(run_spans[1]),
        Some(first_symbol)
    );

    // Without any capability every process spelling is an ordinary
    // undefined name.
    let module = parse_source(source);
    let ungranted = resolve_module(&module);
    let undefined = codes(&ungranted)
        .iter()
        .filter(|code| code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined,
        7,
        "seven ungranted process uses are seven E2002s: {:?}",
        codes(&ungranted)
    );
    assert_eq!(
        ungranted
            .resolution
            .symbol_at(spans_of(source, "__process_run")[0]),
        None
    );

    // A partial capability binds only the granted operation.
    let output = resolve_trusted(source, &[TrustedPrivateOp::ProcessRun]);
    assert_eq!(
        codes(&output).len(),
        5,
        "only the granted run op binds: {:?}",
        output.diagnostics
    );
    assert!(
        output
            .resolution
            .symbol_at(spans_of(source, "__process_run")[0])
            .is_some()
    );
    assert_eq!(
        output
            .resolution
            .symbol_at(spans_of(source, "__process_status")[0]),
        None
    );
}

#[test]
fn user_declarations_shadow_process_ops_even_with_capability() {
    let source = concat!(
        "fn __process_run(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __process_status(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__process_run(41))\n",
        "    print(__process_status(41))\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "the user declarations shadow cleanly: {:?}",
        output.diagnostics
    );
    for name in ["__process_run", "__process_status"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 2, "{name}");
        let decl = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} user declaration"));
        assert_eq!(
            output.resolution.symbols().get(decl).map(|s| s.kind),
            Some(SymbolKind::Function),
            "{name} is the user's function, not a builtin"
        );
        assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
    }

    // A local binding of the same spelling shadows identically.
    let source = concat!(
        "fn main():\n",
        "    let __process_stdout = 3\n",
        "    print(__process_stdout)\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "__process_stdout");
    assert_eq!(spans.len(), 2);
    let decl = output
        .resolution
        .symbol_at(spans[0])
        .expect("local declaration");
    assert_eq!(
        output.resolution.symbols().get(decl).map(|s| s.kind),
        Some(SymbolKind::Local)
    );
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
}

#[test]
fn process_child_ops_bind_as_shared_builtins_only_with_capability() {
    // ADR-031: the ten `__process_*` child operations bind exactly
    // like the ADR-029 operations — one shared builtin symbol per
    // operation under capability, ordinary undefined names without.
    let source = concat!(
        "fn probe(v: int) -> int:\n",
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
        "    let again = __process_spawn(v, v)\n",
        "    return v\n",
    );
    let output = resolve_trusted(source, &ALL_TRUSTED_OPS);
    assert!(
        output.diagnostics.is_empty(),
        "granted child ops resolve cleanly: {:?}",
        output.diagnostics
    );
    for name in [
        "__process_pump",
        "__process_stdout_chunk",
        "__process_stderr_chunk",
        "__process_close_stdin",
        "__process_exited",
        "__process_done",
        "__process_finish",
        "__process_cancel",
        "__process_stdin_closed",
    ] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 1, "{name}");
        let symbol = output
            .resolution
            .symbol_at(spans[0])
            .unwrap_or_else(|| panic!("{name} use must record a symbol"));
        assert_eq!(
            output.resolution.symbols().get(symbol).map(|s| s.kind),
            Some(SymbolKind::Builtin),
            "{name} binds as a builtin under capability"
        );
    }
    // Repeated uses of one operation share one builtin symbol.
    let spawn_spans = spans_of(source, "__process_spawn");
    assert_eq!(spawn_spans.len(), 2);
    let first_symbol = output
        .resolution
        .symbol_at(spawn_spans[0])
        .expect("first spawn use");
    assert_eq!(
        output.resolution.symbol_at(spawn_spans[1]),
        Some(first_symbol)
    );

    // Without any capability every child spelling is an ordinary
    // undefined name (eleven uses, spawn twice).
    let module = parse_source(source);
    let ungranted = resolve_module(&module);
    let undefined = codes(&ungranted)
        .iter()
        .filter(|code| code.as_str() == "E2002")
        .count();
    assert_eq!(
        undefined,
        11,
        "eleven ungranted child uses are eleven E2002s: {:?}",
        codes(&ungranted)
    );
    assert_eq!(
        ungranted
            .resolution
            .symbol_at(spans_of(source, "__process_spawn")[0]),
        None
    );

    // A user declaration of a child spelling shadows the trusted
    // binding even under capability.
    let shadow_source = concat!(
        "fn __process_spawn(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__process_spawn(41))\n",
    );
    let shadowed = resolve_trusted(shadow_source, &ALL_TRUSTED_OPS);
    assert!(
        shadowed.diagnostics.is_empty(),
        "the user declaration shadows cleanly: {:?}",
        shadowed.diagnostics
    );
    let spans = spans_of(shadow_source, "__process_spawn");
    assert_eq!(spans.len(), 2);
    let decl = shadowed
        .resolution
        .symbol_at(spans[0])
        .expect("user declaration");
    assert_eq!(
        shadowed.resolution.symbols().get(decl).map(|s| s.kind),
        Some(SymbolKind::Function),
        "__process_spawn is the user's function, not a builtin"
    );
    assert_eq!(shadowed.resolution.symbol_at(spans[1]), Some(decl));
}

#[test]
fn f06_binary_operations_need_their_own_capability() {
    for &op in &ALL_TRUSTED_OPS[32..] {
        let source = format!("fn probe():\n    {}()\n", op.name());
        assert!(!resolve_trusted(&source, &[op]).has_errors());
        let wrong = resolve_trusted(&source, &ALL_TRUSTED_OPS[..32]);
        assert!(wrong.diagnostics.iter().any(|d| d.code.as_str() == "E2002"));
    }
}
