//! Type-checker tests for Stage 6 iteration sources and scoped borrows.

use yom_ast::StmtKind;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{ForSourceInfo, ForSourceKind, Type, check_module};

fn checked(source: &str) -> yom_types::TypeCheckResult {
    let file = SourceFile::new(SourceId::from_index(0), "iteration.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    check_module(&parsed.module, &resolved.resolution)
}

fn codes(source: &str) -> Vec<String> {
    checked(source)
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == yom_diagnostics::Severity::Error)
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn expect_clean(source: &str) -> yom_types::TypeCheckResult {
    let result = checked(source);
    assert!(
        !result.has_errors(),
        "expected clean check, got {:?}",
        result.diagnostics
    );
    result
}

fn expect_code(source: &str, code: DiagnosticCode) {
    let found = codes(source);
    assert!(
        found.contains(&code.as_str().to_owned()),
        "expected {} in {found:?}",
        code.as_str()
    );
}

#[test]
fn records_iteration_source_metadata_for_each_form() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "impl Iterator[int] for Counter:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        return Option.None\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    for x in xs:\n",
        "        print(x)\n",
        "    var arr: [bool; 2] = [true, false]\n",
        "    for x in move arr:\n",
        "        print(x)\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    for k in m:\n",
        "        print(k)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    for x in s:\n",
        "        print(x)\n",
        "    let c = Counter { n: 1 }\n",
        "    for x in move c:\n",
        "        print(x)\n",
    );
    let file = SourceFile::new(SourceId::from_index(0), "iteration.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let result = check_module(&parsed.module, &resolved.resolution);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let infos: Vec<ForSourceInfo> = parsed.module.functions[0]
        .body
        .statements
        .iter()
        .filter(|statement| matches!(statement.kind, StmtKind::For { .. }))
        .map(|statement| {
            result
                .info
                .for_source(statement.span)
                .cloned()
                .expect("for source metadata")
        })
        .collect();
    let kinds: Vec<ForSourceKind> = infos.iter().map(|info| info.kind).collect();
    assert_eq!(
        kinds,
        vec![
            ForSourceKind::List,
            ForSourceKind::Array,
            ForSourceKind::MapKeys,
            ForSourceKind::Set,
            ForSourceKind::Iterator,
        ],
        "{kinds:?}"
    );
    let iterator = infos
        .iter()
        .find(|info| info.kind == ForSourceKind::Iterator)
        .expect("iterator metadata");
    assert_eq!(iterator.item, Type::int());
    assert!(iterator.next_method.is_some());
    assert!(matches!(iterator.option_type, Some(Type::Enum(_))));
}

#[test]
fn range_bounds_adapt_literals_and_reject_mismatched_widths() {
    expect_clean(concat!(
        "fn main():\n",
        "    let end: u8 = 3\n",
        "    for i in 0..end:\n",
        "        print(i)\n",
        "    let start: i8 = -2\n",
        "    for i in start..2:\n",
        "        print(i)\n",
    ));
    expect_clean(concat!(
        "fn repeat[T](end: u8, value: T) -> int:\n",
        "    var n = 0\n",
        "    for i in 0..end:\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn main():\n",
        "    print(repeat(2, true))\n",
    ));
    expect_code(
        concat!(
            "fn main():\n",
            "    let a: u8 = 0\n",
            "    let b: u16 = 3\n",
            "    for i in a..b:\n",
            "        print(i)\n",
        ),
        DiagnosticCode::TYPE_MISMATCH,
    );
    expect_code(
        "fn main():\n    for i in 0..\"x\":\n        print(i)\n",
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        "fn main():\n    for mut i in 0..3:\n        print(i)\n",
        DiagnosticCode::INVALID_OPERATION,
    );
}

#[test]
fn loop_mode_borrow_and_escape_errors_are_reported() {
    expect_code(
        concat!(
            "fn main():\n",
            "    let xs: List[int] = List[int]()\n",
            "    for mut x in xs:\n",
            "        x += 1\n",
        ),
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
    expect_code(
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        xs.clear()\n",
        ),
        DiagnosticCode::CONFLICTING_BORROW,
    );
    expect_code(
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        for mut y in xs:\n",
            "            y += 1\n",
        ),
        DiagnosticCode::CONFLICTING_BORROW,
    );
    expect_code(
        concat!(
            "fn main():\n",
            "    var s: Set[int] = Set[int]()\n",
            "    for mut x in s:\n",
            "        print(x)\n",
        ),
        DiagnosticCode::INVALID_OPERATION,
    );
    expect_code(
        concat!(
            "fn consume(take s: string) -> int:\n",
            "    return 0\n",
            "fn main():\n",
            "    var words: List[string] = List[string]()\n",
            "    for w in words:\n",
            "        consume(move w)\n",
        ),
        DiagnosticCode::USE_AFTER_MOVE,
    );
    expect_code(
        concat!(
            "fn first[T](xs: List[T], fallback: T) -> T:\n",
            "    for x in xs:\n",
            "        let alias = x\n",
            "        return alias\n",
            "    return fallback\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        DiagnosticCode::USE_AFTER_MOVE,
    );
    expect_code(
        concat!(
            "fn drain[I](take it: I) -> int:\n",
            "    var n = 0\n",
            "    for x in move it:\n",
            "        n = n + 1\n",
            "    return n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
    );
}

#[test]
fn nested_read_and_disjoint_mut_loops_are_allowed() {
    expect_clean(concat!(
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    var ys: List[int] = List[int]()\n",
        "    for x in xs:\n",
        "        for y in xs:\n",
        "            print(x + y)\n",
        "        for mut z in ys:\n",
        "            z += x\n",
    ));
}
