//! ADR-029 HIR tests: trusted `__env_*`/`__fs_*` calls lower to
//! `CallTarget::Env` keyed by the single `yom_types::EnvOp`
//! descriptor, preserving the written `mut`/`move` argument wrappers
//! and checked types, while user declarations of the same spellings
//! stay ordinary `CallTarget::Function` calls.

use yom_hir::{CallTarget, HirExprKind, HirStmtKind, lower_module};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{Resolution, TrustedPrivateOp, resolve_module_with_trusted_ops};
use yom_source::{SourceFile, SourceId};
use yom_types::{EnvOp, Primitive, Type, check_module};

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

struct Lowered {
    resolution: Resolution,
    hir: yom_hir::HirModule,
}

fn lower_trusted(source: &str) -> Lowered {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module_with_trusted_ops(&parsed.module, &ALL_TRUSTED_OPS);
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_module(&parsed.module, &resolved.resolution, &checked.info)
        .expect("valid module lowers");
    Lowered {
        resolution: resolved.resolution,
        hir,
    }
}

/// One `(target, args)` pair found by walking expressions and
/// statements; nested calls inside the walked forms are recorded in
/// evaluation order (outer call before its arguments' calls).
#[derive(Debug)]
struct FoundCall {
    target: CallTarget,
    args: Vec<yom_hir::HirExpr>,
}

fn collect_calls(lowered: &Lowered) -> Vec<FoundCall> {
    fn walk_expr(expr: &yom_hir::HirExpr, calls: &mut Vec<FoundCall>) {
        match &expr.kind {
            HirExprKind::Call { target, args } => {
                calls.push(FoundCall {
                    target: *target,
                    args: args.clone(),
                });
                for arg in args {
                    walk_expr(arg, calls);
                }
            }
            HirExprKind::Unary { operand, .. } => walk_expr(operand, calls),
            HirExprKind::Binary { left, right, .. } => {
                walk_expr(left, calls);
                walk_expr(right, calls);
            }
            HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
                walk_expr(inner, calls);
            }
            HirExprKind::Old(inner) => walk_expr(inner, calls),
            HirExprKind::Propagate { operand, .. } => walk_expr(operand, calls),
            HirExprKind::Member { object, .. } => walk_expr(object, calls),
            HirExprKind::Index { object, index, .. } => {
                walk_expr(object, calls);
                walk_expr(index, calls);
            }
            HirExprKind::StructLit { fields, .. } => {
                for (_, value) in fields {
                    walk_expr(value, calls);
                }
            }
            HirExprKind::ArrayLit(elements) => {
                for element in elements {
                    walk_expr(element, calls);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => walk_expr(value, calls),
            HirExprKind::EnumLit { args, .. } => {
                for arg in args {
                    walk_expr(arg, calls);
                }
            }
            HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
        }
    }

    fn walk_block(block: &yom_hir::HirBlock, calls: &mut Vec<FoundCall>) {
        for statement in &block.statements {
            match &statement.kind {
                HirStmtKind::Let {
                    value: Some(value), ..
                } => walk_expr(value, calls),
                HirStmtKind::Let { .. } => {}
                HirStmtKind::Assign { value, .. } => walk_expr(value, calls),
                HirStmtKind::Expr(expr) => walk_expr(expr, calls),
                HirStmtKind::Return { value: Some(value) } => walk_expr(value, calls),
                HirStmtKind::Return { value: None } => {}
                HirStmtKind::Assert { condition } => walk_expr(condition, calls),
                HirStmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    walk_expr(condition, calls);
                    walk_block(then_block, calls);
                    if let Some(else_block) = else_block {
                        walk_block(else_block, calls);
                    }
                }
                HirStmtKind::For {
                    source,
                    invariants,
                    body,
                    ..
                } => {
                    match source {
                        yom_hir::HirForSource::Range { start, end, .. } => {
                            walk_expr(start, calls);
                            walk_expr(end, calls);
                        }
                        yom_hir::HirForSource::Array { value, .. }
                        | yom_hir::HirForSource::List { value }
                        | yom_hir::HirForSource::MapKeys { value }
                        | yom_hir::HirForSource::Set { value }
                        | yom_hir::HirForSource::Iterator { value, .. } => {
                            walk_expr(value, calls);
                        }
                    }
                    for invariant in invariants {
                        walk_expr(&invariant.expr, calls);
                    }
                    walk_block(body, calls);
                }
                HirStmtKind::With { value, body, .. } => {
                    walk_expr(value, calls);
                    walk_block(body, calls);
                }
                HirStmtKind::While {
                    condition, body, ..
                } => {
                    walk_expr(condition, calls);
                    walk_block(body, calls);
                }
                HirStmtKind::Match { scrutinee, arms } => {
                    walk_expr(scrutinee, calls);
                    for arm in arms {
                        walk_block(&arm.body, calls);
                    }
                }
                HirStmtKind::Break | HirStmtKind::Continue => {}
            }
        }
    }

    let mut calls = Vec::new();
    for function in &lowered.hir.functions {
        walk_block(&function.body, &mut calls);
        for clause in &function.contracts {
            walk_expr(&clause.expr, &mut calls);
        }
    }
    for test in &lowered.hir.tests {
        walk_block(&test.body, &mut calls);
    }
    calls
}

fn local_name(lowered: &Lowered, expr: &yom_hir::HirExpr) -> String {
    let HirExprKind::Local(symbol) = &expr.kind else {
        panic!("expected a local argument, found {:?}", expr.kind);
    };
    lowered
        .resolution
        .symbols()
        .get(*symbol)
        .map(|symbol| symbol.name.clone())
        .expect("local symbol is recorded")
}

#[test]
fn trusted_env_calls_lower_to_env_targets_with_written_modes() {
    let source = concat!(
        "fn main() -> int:\n",
        "    var args = __env_empty_args()\n",
        "    let snapshot = __env_args()\n",
        "    let value = \"x\"\n",
        "    __env_append(mut args, move value)\n",
        "    let first = __env_at(args, 0)\n",
        "    let setting = __env_get(\"NAME\")\n",
        "    let contents = __fs_read_text(\"settings.txt\")\n",
        "    let saved = __fs_write_text(\"settings.txt\", \"x\")\n",
        "    return __env_count(args)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    assert_eq!(
        targets,
        [
            CallTarget::Env(EnvOp::EmptyArgs),
            CallTarget::Env(EnvOp::Args),
            CallTarget::Env(EnvOp::Append),
            CallTarget::Env(EnvOp::At),
            CallTarget::Env(EnvOp::Get),
            CallTarget::Env(EnvOp::ReadText),
            CallTarget::Env(EnvOp::WriteText),
            CallTarget::Env(EnvOp::Count),
        ]
    );

    // Append keeps the written wrappers exactly: `mut` on the list,
    // `move` on the string, each still naming its binding.
    let append = &calls[2];
    assert_eq!(append.args.len(), 2);
    let HirExprKind::MutArg(list) = &append.args[0].kind else {
        panic!("append list argument keeps its `mut` wrapper");
    };
    assert_eq!(local_name(&lowered, list), "args");
    assert_eq!(list.ty, Type::Arguments);
    let HirExprKind::MoveArg(text) = &append.args[1].kind else {
        panic!("append text argument keeps its `move` wrapper");
    };
    assert_eq!(local_name(&lowered, text), "value");

    // Count/at arguments stay plain reads of the same binding.
    let at = &calls[3];
    assert_eq!(at.args.len(), 2);
    assert!(!matches!(at.args[0].kind, HirExprKind::MutArg(_)));
    assert!(!matches!(at.args[0].kind, HirExprKind::MoveArg(_)));
    assert_eq!(local_name(&lowered, &at.args[0]), "args");
    assert_eq!(at.args[1].ty, Type::int());

    let count = &calls[7];
    assert_eq!(count.args.len(), 1);
    assert_eq!(local_name(&lowered, &count.args[0]), "args");

    // Get/read/write arguments are plain reads of string values: no
    // `mut`/`move` wrappers are preserved on them.
    for (index, arity) in [(4_usize, 1_usize), (5_usize, 1_usize), (6_usize, 2_usize)] {
        let call = &calls[index];
        assert_eq!(call.args.len(), arity, "call {index} arity");
        for arg in &call.args {
            assert!(
                !matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)),
                "call {index} keeps plain-read arguments"
            );
            assert_eq!(arg.ty, Type::Primitive(Primitive::String));
        }
    }
}

#[test]
fn trusted_wrapper_shape_lowers_env_call_only_at_intrinsic_site() {
    // The wrapper body forwards `mut args`/`move value` into the
    // intrinsic, which alone lowers to `CallTarget::Env`; a caller
    // of the wrapper lowers to the ordinary function target.
    let source = concat!(
        "fn append(mut args: Arguments, take value: string):\n",
        "    __env_append(mut args, move value)\n",
        "fn main() -> int:\n",
        "    var args = __env_empty_args()\n",
        "    let value = \"x\"\n",
        "    append(mut args, move value)\n",
        "    return __env_count(args)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();

    let wrapper = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "append")
        .expect("append wrapper");
    assert_eq!(
        targets,
        [
            CallTarget::Env(EnvOp::Append),
            CallTarget::Env(EnvOp::EmptyArgs),
            CallTarget::Function(wrapper.symbol),
            CallTarget::Env(EnvOp::Count),
        ]
    );
}

#[test]
fn user_function_with_env_spelling_stays_an_ordinary_call() {
    let source = concat!(
        "fn __env_count(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__env_count(41))\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();

    let shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__env_count")
        .expect("user __env_count function");
    assert_eq!(
        targets,
        [CallTarget::Print, CallTarget::Function(shadow.symbol),],
        "the user call inside print carries no env target"
    );
}

#[test]
fn user_functions_with_get_and_fs_spellings_stay_ordinary_calls() {
    let source = concat!(
        "fn __fs_read_text(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __env_get(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __fs_write_text(value: int):\n",
        "    print(value)\n",
        "fn main():\n",
        "    print(__fs_read_text(41))\n",
        "    print(__env_get(41))\n",
        "    __fs_write_text(1)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    let read_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__fs_read_text")
        .expect("user __fs_read_text function");
    let get_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__env_get")
        .expect("user __env_get function");
    let write_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__fs_write_text")
        .expect("user __fs_write_text function");
    assert_eq!(
        targets,
        [
            // The user function body: print(value).
            CallTarget::Print,
            // main: print(__fs_read_text(41)), print(__env_get(41)), __fs_write_text(1).
            CallTarget::Print,
            CallTarget::Function(read_shadow.symbol),
            CallTarget::Print,
            CallTarget::Function(get_shadow.symbol),
            CallTarget::Function(write_shadow.symbol),
        ],
        "user get/fs declarations carry no env target"
    );
    assert!(
        !targets.contains(&CallTarget::Env(EnvOp::ReadText))
            && !targets.contains(&CallTarget::Env(EnvOp::Get))
            && !targets.contains(&CallTarget::Env(EnvOp::WriteText))
    );
}

#[test]
fn trusted_json_calls_lower_to_env_targets_with_read_arguments() {
    // No new CallTarget variant: every `__json_*` intrinsic lowers
    // through the existing `CallTarget::Env(EnvOp)` descriptor.
    // The JsonError constructions exercise fallback enum adoption
    // in lowering without producing call targets.
    let source = concat!(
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
        "fn bad() -> JsonError:\n",
        "    return JsonError.InvalidSyntax(3)\n",
        "fn wrong() -> JsonError:\n",
        "    return JsonError.WrongKind\n",
        "fn main():\n",
        "    let parsed = __json_parse(\"{}\")\n",
        "    print(1)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    assert_eq!(
        targets,
        [
            CallTarget::Env(EnvOp::JsonParse),
            CallTarget::Env(EnvOp::JsonSerialize),
            CallTarget::Env(EnvOp::JsonField),
            CallTarget::Env(EnvOp::JsonAt),
            CallTarget::Env(EnvOp::JsonAsString),
            CallTarget::Env(EnvOp::JsonAsInt),
            CallTarget::Env(EnvOp::JsonAsBool),
            CallTarget::Env(EnvOp::JsonIsNull),
            CallTarget::Env(EnvOp::JsonParse),
            CallTarget::Print,
        ],
        "json intrinsics lower only to Env targets"
    );

    // Every JSON argument stays a plain read: no wrappers, and the
    // checked types are the descriptor's.
    let expected_arg_types: Vec<Vec<Type>> = vec![
        vec![Type::primitive(Primitive::String)],
        vec![Type::JsonValue],
        vec![Type::JsonValue, Type::primitive(Primitive::String)],
        vec![Type::JsonValue, Type::int()],
        vec![Type::JsonValue],
        vec![Type::JsonValue],
        vec![Type::JsonValue],
        vec![Type::JsonValue],
        vec![Type::primitive(Primitive::String)],
        vec![Type::int()],
    ];
    assert_eq!(calls.len(), expected_arg_types.len());
    for (call, expected) in calls.iter().zip(&expected_arg_types) {
        let arg_types: Vec<Type> = call.args.iter().map(|arg| arg.ty).collect();
        assert_eq!(&arg_types, expected, "args for {:?}", call.target);
        for arg in &call.args {
            assert!(
                !matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)),
                "json call {:?} keeps plain-read arguments",
                call.target
            );
        }
    }
    // The parse result carries the JsonValue handle type.
    assert_eq!(calls[0].target, CallTarget::Env(EnvOp::JsonParse));
}

#[test]
fn user_functions_with_json_spellings_stay_ordinary_calls() {
    let source = concat!(
        "fn __json_parse(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __json_is_null(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __json_serialize(value: int):\n",
        "    print(value)\n",
        "fn main():\n",
        "    print(__json_parse(41))\n",
        "    print(__json_is_null(41))\n",
        "    __json_serialize(1)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    let parse_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__json_parse")
        .expect("user __json_parse function");
    let null_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__json_is_null")
        .expect("user __json_is_null function");
    let serialize_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__json_serialize")
        .expect("user __json_serialize function");
    assert_eq!(
        targets,
        [
            // The user __json_serialize body: print(value).
            CallTarget::Print,
            // main: print(__json_parse(41)), print(__json_is_null(41)), __json_serialize(1).
            CallTarget::Print,
            CallTarget::Function(parse_shadow.symbol),
            CallTarget::Print,
            CallTarget::Function(null_shadow.symbol),
            CallTarget::Function(serialize_shadow.symbol),
        ],
        "user json declarations carry no env target"
    );
    assert!(
        !targets.contains(&CallTarget::Env(EnvOp::JsonParse))
            && !targets.contains(&CallTarget::Env(EnvOp::JsonSerialize))
            && !targets.contains(&CallTarget::Env(EnvOp::JsonIsNull))
    );
}

#[test]
fn trusted_process_calls_lower_to_env_targets_with_read_arguments() {
    // No new CallTarget variant: every `__process_*` intrinsic
    // lowers through the existing `CallTarget::Env(EnvOp)`
    // descriptor.
    let source = concat!(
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
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    assert_eq!(
        targets,
        [
            CallTarget::Env(EnvOp::ProcessRun),
            CallTarget::Env(EnvOp::ProcessStdout),
            CallTarget::Env(EnvOp::ProcessStderr),
            CallTarget::Env(EnvOp::ProcessStatus),
            CallTarget::Env(EnvOp::ProcessRunWithLimit),
            CallTarget::Env(EnvOp::ProcessRunStreamed),
            CallTarget::Print,
        ],
        "process intrinsics lower only to Env targets"
    );

    // Every process argument stays a plain read: no wrappers, and
    // the checked types are the descriptor's.
    let expected_arg_types: Vec<Vec<Type>> = vec![
        vec![Type::primitive(Primitive::String), Type::Arguments],
        vec![Type::ProcessOutput],
        vec![Type::ProcessOutput],
        vec![Type::ProcessOutput],
        vec![
            Type::primitive(Primitive::String),
            Type::Arguments,
            Type::int(),
        ],
        vec![Type::primitive(Primitive::String), Type::Arguments],
        vec![Type::int()],
    ];
    assert_eq!(calls.len(), expected_arg_types.len());
    for (call, expected) in calls.iter().zip(&expected_arg_types) {
        let arg_types: Vec<Type> = call.args.iter().map(|arg| arg.ty).collect();
        assert_eq!(&arg_types, expected, "args for {:?}", call.target);
        for arg in &call.args {
            assert!(
                !matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)),
                "process call {:?} keeps plain-read arguments",
                call.target
            );
        }
    }
}

#[test]
fn user_functions_with_process_spellings_stay_ordinary_calls() {
    let source = concat!(
        "fn __process_run(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __process_status(value: int) -> int:\n",
        "    return value + 1\n",
        "fn __process_stdout(value: int):\n",
        "    print(value)\n",
        "fn __process_run_with_limit(value: int) -> int:\n",
        "    return value + 1\n",
        "fn main():\n",
        "    print(__process_run(41))\n",
        "    print(__process_status(41))\n",
        "    print(__process_run_with_limit(41))\n",
        "    __process_stdout(1)\n",
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    let run_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__process_run")
        .expect("user __process_run function");
    let status_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__process_status")
        .expect("user __process_status function");
    let stdout_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__process_stdout")
        .expect("user __process_stdout function");
    let limit_shadow = lowered
        .hir
        .functions
        .iter()
        .find(|function| function.name == "__process_run_with_limit")
        .expect("user __process_run_with_limit function");
    assert_eq!(
        targets,
        [
            // The user __process_stdout body: print(value).
            CallTarget::Print,
            // main: print(__process_run(41)), print(__process_status(41)),
            // print(__process_run_with_limit(41)), __process_stdout(1).
            CallTarget::Print,
            CallTarget::Function(run_shadow.symbol),
            CallTarget::Print,
            CallTarget::Function(status_shadow.symbol),
            CallTarget::Print,
            CallTarget::Function(limit_shadow.symbol),
            CallTarget::Function(stdout_shadow.symbol),
        ],
        "user process declarations carry no env target"
    );
    assert!(
        !targets.contains(&CallTarget::Env(EnvOp::ProcessRun))
            && !targets.contains(&CallTarget::Env(EnvOp::ProcessStdout))
            && !targets.contains(&CallTarget::Env(EnvOp::ProcessStatus))
            && !targets.contains(&CallTarget::Env(EnvOp::ProcessRunWithLimit))
            && !targets.contains(&CallTarget::Env(EnvOp::ProcessRunStreamed))
    );
}

#[test]
fn trusted_process_child_calls_lower_to_env_targets_with_written_modes() {
    // ADR-031: no new CallTarget variant — every `__process_*`
    // child intrinsic lowers through `CallTarget::Env(EnvOp)`, and
    // the written `mut child` wrappers survive exactly on the
    // mutating operations (pump, close_stdin, finish, cancel).
    let source = concat!(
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
    );
    let lowered = lower_trusted(source);
    let calls = collect_calls(&lowered);
    let targets: Vec<CallTarget> = calls.iter().map(|call| call.target).collect();
    assert_eq!(
        targets,
        [
            CallTarget::Env(EnvOp::ProcessSpawn),
            CallTarget::Env(EnvOp::ProcessPump),
            CallTarget::Env(EnvOp::ProcessStdoutChunk),
            CallTarget::Env(EnvOp::ProcessStderrChunk),
            CallTarget::Env(EnvOp::ProcessCloseStdin),
            CallTarget::Env(EnvOp::ProcessExited),
            CallTarget::Env(EnvOp::ProcessDone),
            CallTarget::Env(EnvOp::ProcessFinish),
            CallTarget::Env(EnvOp::ProcessCancel),
            CallTarget::Env(EnvOp::ProcessStdinClosed),
            CallTarget::Print,
        ],
        "child intrinsics lower only to Env targets, in descriptor order"
    );

    let expected_arg_types: Vec<Vec<Type>> = vec![
        vec![Type::primitive(Primitive::String), Type::Arguments],
        vec![
            Type::Child,
            Type::primitive(Primitive::Buffer),
            Type::int(),
            Type::int(),
        ],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::Child],
        vec![Type::int()],
    ];
    assert_eq!(calls.len(), expected_arg_types.len());
    for (call, expected) in calls.iter().zip(&expected_arg_types) {
        let arg_types: Vec<Type> = call.args.iter().map(|arg| arg.ty).collect();
        assert_eq!(&arg_types, expected, "args for {:?}", call.target);
    }

    // The mutating operations keep the written `mut` wrapper on the
    // child argument, still naming its binding; every other
    // argument stays a plain read.
    for index in [1_usize, 4, 7, 8] {
        let call = &calls[index];
        let HirExprKind::MutArg(child) = &call.args[0].kind else {
            panic!("{:?} keeps its `mut` wrapper", call.target);
        };
        assert_eq!(local_name(&lowered, child), "child");
        assert_eq!(child.ty, Type::Child);
    }
    for (index, arg) in calls[1].args.iter().enumerate().skip(1) {
        assert!(
            !matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)),
            "pump input argument {index} stays a plain read"
        );
    }
    for call in [
        &calls[0], &calls[2], &calls[3], &calls[5], &calls[6], &calls[9],
    ] {
        for arg in &call.args {
            assert!(
                !matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)),
                "read-only child call {:?} keeps plain reads",
                call.target
            );
        }
    }
}

#[test]
fn f06_binary_operations_lower_by_granted_identity() {
    let lowered = lower_trusted(
        r#"fn transfer(mut data: buffer, source: buffer, path: string):
    __buffer_reserve(mut data, 4)
    __buffer_append_range(mut data, source, 0, 1)
    __buffer_copy_within(mut data, 0, 0, 1)
    __buffer_store(mut data, 0, 255)
    let saved = __fs_write_bytes(path, data)
    let loaded = __fs_read_bytes(path, 3)
"#,
    );
    let calls = collect_calls(&lowered);
    assert_eq!(
        calls.iter().map(|c| c.target).collect::<Vec<_>>(),
        [
            EnvOp::BufferReserve,
            EnvOp::BufferAppendRange,
            EnvOp::BufferCopyWithin,
            EnvOp::BufferStore,
            EnvOp::WriteBytes,
            EnvOp::ReadBytes
        ]
        .map(CallTarget::Env)
    );
}
