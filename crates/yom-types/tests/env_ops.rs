//! ADR-029 argument-bindings type tests: the single `EnvOp`
//! descriptor in `yom-types` (spellings via the resolver trusted
//! identities, modes, canonical signatures), trusted `__env_*`
//! calls projected onto the ordinary function-call mode path,
//! contract-predicate exclusion direct and through wrappers, and
//! user-declaration shadowing of the trusted spellings.

use std::collections::HashSet;

use yom_ast::ParamMode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{
    ResolveOutput, TrustedPrivateOp, resolve_module, resolve_module_with_trusted_ops,
};
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::{
    CanonicalType, EnvOp, OsEnum, Primitive, TypeCheckResult, check_module,
};

const ALL_ENV_OPS: [TrustedPrivateOp; 5] = [
    TrustedPrivateOp::EnvArgs,
    TrustedPrivateOp::EnvEmptyArgs,
    TrustedPrivateOp::EnvAppend,
    TrustedPrivateOp::EnvCount,
    TrustedPrivateOp::EnvAt,
];

fn parse_and_resolve_trusted(source: &str) -> (yom_ast::Module, ResolveOutput) {
    let file = SourceFile::new(SourceId::from_index(0), "env_ops.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module_with_trusted_ops(&parsed.module, &ALL_ENV_OPS);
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
        ]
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
    ];
    let expected_trusted = [
        TrustedPrivateOp::EnvArgs,
        TrustedPrivateOp::EnvEmptyArgs,
        TrustedPrivateOp::EnvAppend,
        TrustedPrivateOp::EnvCount,
        TrustedPrivateOp::EnvAt,
    ];
    for ((op, name), trusted) in EnvOp::ALL
        .into_iter()
        .zip(expected_names)
        .zip(expected_trusted)
    {
        assert_eq!(op.name(), name, "spelling for {op:?}");
        assert_eq!(op.trusted(), trusted, "trusted identity for {op:?}");
        assert_eq!(
            trusted.name(),
            op.name(),
            "one spelling source for {op:?}"
        );
    }

    assert_eq!(EnvOp::Args.modes(), &[] as &[ParamMode]);
    assert_eq!(EnvOp::EmptyArgs.modes(), &[] as &[ParamMode]);
    assert_eq!(
        EnvOp::Append.modes(),
        &[ParamMode::Mut, ParamMode::Take]
    );
    assert_eq!(EnvOp::Count.modes(), &[ParamMode::Read]);
    assert_eq!(
        EnvOp::At.modes(),
        &[ParamMode::Read, ParamMode::Read]
    );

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
    assert_eq!(
        append.param_modes,
        [ParamMode::Mut, ParamMode::Take]
    );
    assert_eq!(
        append.return_type,
        CanonicalType::Primitive(Primitive::Void)
    );

    let count = EnvOp::Count.signature(span);
    assert_eq!(count.params, [CanonicalType::Arguments]);
    assert_eq!(count.param_names, ["args"]);
    assert_eq!(
        count.return_type,
        CanonicalType::Primitive(Primitive::Int)
    );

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
        "fn main() -> int:\n",
        "    var args = __env_empty_args()\n",
        "    let value = \"x\"\n",
        "    __env_append(mut args, move value)\n",
        "    let first = __env_at(args, 0)\n",
        "    return __env_count(args)\n",
    ));

    // The materialized return specializations are the canonical
    // ones, shared with annotations of the same shape.
    let result = checked
        .info
        .enum_by_name("Result[Arguments, EnvError]")
        .expect("Result[Arguments, EnvError] specialization");
    assert_eq!(
        checked.info.canonical_type_of(yom_types::Type::Enum(result.symbol)),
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
        checked.info.canonical_type_of(yom_types::Type::Enum(option.symbol)),
        Some(CanonicalType::Option(Box::new(CanonicalType::Primitive(
            Primitive::String
        ))))
    );
    assert!(!option.copyable, "Option[string] is non-Copy");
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
    expect_any_code(
        "fn f() -> int:\n    return __env_count(1)\n",
        "E2005",
    );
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
fn env_calls_are_excluded_from_contract_predicates() {
    // Direct trusted calls are impure in `requires`/`ensures`.
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    requires __env_count(args) == 0\n",
            "    return 0\n",
        ),
        "E2013",
    );
    expect_any_code(
        concat!(
            "fn f(args: Arguments) -> int:\n",
            "    ensures __env_count(args) == 0\n",
            "    return 0\n",
        ),
        "E2013",
    );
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
