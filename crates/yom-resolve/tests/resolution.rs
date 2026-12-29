//! Name resolution tests: nested scopes, shadowing, undefined and duplicate
//! names, builtin and function symbol resolution.

use yom_ast::Module;
use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::{ResolveOutput, SymbolKind, resolve_module};
use yom_source::{SourceFile, SourceId, SourceSpan};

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

fn resolve(source: &str) -> ResolveOutput {
    resolve_module(&parse_source(source))
}

#[test]
fn generic_headers_never_silently_become_concrete() {
    for source in [
        "struct Box[T]:\n    value: int\n",
        "enum Choice[T]:\n    Empty\n",
    ] {
        assert_eq!(codes(&resolve(source)), ["E2032"]);
    }
    for source in [
        "fn bad[T, T]():\n    print(1)\n",
        "struct Box[T, T]:\n    value: T\n",
        "enum Choice[T, T]:\n    Empty\n",
    ] {
        let output = resolve(source);
        assert_eq!(codes(&output), ["E2003"]);
        let first = spans_of(source, "T")[0];
        assert_eq!(output.diagnostics[0].related[0].span, Some(first));
    }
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
fn nested_scopes_resolve_uses_to_the_shadowing_binding() {
    let source = concat!(
        "fn main():\n",
        "    let x = 1\n",
        "    if true:\n",
        "        let x = 2\n",
        "        let y = x\n",
        "    let z = x\n",
    );
    let module = parse_source(source);
    let output = resolve_module(&module);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);

    let x_spans = spans_of(source, "x");
    // Occurrences: outer decl, inner decl, y initializer use, z initializer use.
    assert_eq!(x_spans.len(), 4);
    let outer_decl = output.resolution.symbol_at(x_spans[0]).expect("outer decl");
    let inner_decl = output.resolution.symbol_at(x_spans[1]).expect("inner decl");
    let inner_use = output.resolution.symbol_at(x_spans[2]).expect("inner use");
    let outer_use = output.resolution.symbol_at(x_spans[3]).expect("outer use");

    assert_ne!(outer_decl, inner_decl);
    assert_eq!(inner_use, inner_decl);
    assert_eq!(outer_use, outer_decl);

    let symbols = output.resolution.symbols();
    assert_eq!(
        symbols.get(outer_decl).map(|s| s.kind),
        Some(SymbolKind::Local)
    );
    assert_eq!(symbols.get(outer_decl).map(|s| s.scope_depth), Some(2));
    assert_eq!(symbols.get(inner_decl).map(|s| s.scope_depth), Some(3));
    assert_eq!(symbols.get(outer_decl).map(|s| s.mutable), Some(false));
}

#[test]
fn initializer_is_resolved_before_its_binding_is_in_scope() {
    // Outer x is visible to the shadowing inner initializer.
    let source = concat!(
        "fn main():\n",
        "    let x = 1\n",
        "    if true:\n",
        "        let x = x\n",
    );
    let module = parse_source(source);
    let output = resolve_module(&module);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let x_spans = spans_of(source, "x");
    assert_eq!(x_spans.len(), 3);
    let outer = output.resolution.symbol_at(x_spans[0]).expect("outer decl");
    let inner_decl = output.resolution.symbol_at(x_spans[1]).expect("inner decl");
    let inner_use = output.resolution.symbol_at(x_spans[2]).expect("inner use");
    assert_ne!(outer, inner_decl);
    assert_eq!(inner_use, outer);

    // At top level there is no outer binding, so `let y = y` is undefined.
    let output = resolve("fn main():\n    let y = y\n");
    assert!(codes(&output).contains(&DiagnosticCode::UNDEFINED_NAME.as_str().to_owned()));
}

#[test]
fn same_scope_duplicate_is_rejected_with_related_span() {
    let source = concat!("fn main():\n", "    let x = 1\n", "    var x = 2\n",);
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["E2003".to_owned()]);
    let diagnostic = &output.diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::DUPLICATE_NAME);
    assert!(diagnostic.message.contains("duplicate declaration of `x`"));
    assert_eq!(diagnostic.related.len(), 1);
    assert!(
        diagnostic.related[0]
            .message
            .contains("previous declaration")
    );
    assert!(diagnostic.related[0].span.is_some());
}

#[test]
fn parameter_and_local_share_the_function_scope() {
    let output = resolve(concat!("fn f(a: int):\n", "    let a = 1\n",));
    assert!(codes(&output).contains(&DiagnosticCode::DUPLICATE_NAME.as_str().to_owned()));
    let kinds: Vec<SymbolKind> = output
        .resolution
        .symbols()
        .symbols()
        .iter()
        .map(|symbol| symbol.kind)
        .collect();
    assert!(kinds.contains(&SymbolKind::Parameter));
    assert!(kinds.contains(&SymbolKind::Local));
}

#[test]
fn duplicate_parameters_are_rejected() {
    let output = resolve("fn f(a: int, a: int):\n    return\n");
    assert_eq!(codes(&output), vec!["E2003".to_owned()]);
}

#[test]
fn sibling_nested_scopes_do_not_leak_bindings() {
    let output = resolve(concat!(
        "fn main():\n",
        "    if true:\n",
        "        let inner = 1\n",
        "    if true:\n",
        "        let copy = inner\n",
    ));
    assert_eq!(codes(&output), vec!["E2002".to_owned()]);
    assert!(output.diagnostics[0].message.contains("`inner`"));
}

#[test]
fn undefined_names_and_undefined_calls_are_reported() {
    let source = concat!(
        "fn main():\n",
        "    let a = missing\n",
        "    missing_call(1)\n",
        "    missing = 2\n",
    );
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["E2002", "E2002", "E2002"]);
    assert_eq!(output.diagnostics.len(), 3);
    for diagnostic in &output.diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::UNDEFINED_NAME);
        assert!(diagnostic.span.is_some());
    }
}

#[test]
fn functions_are_resolved_globally_for_forward_and_recursive_calls() {
    let source = concat!(
        "fn main():\n",
        "    let value = later(1)\n",
        "    print(value)\n",
        "\n",
        "fn later(n: int) -> int:\n",
        "    return later(n - 1)\n",
    );
    let module = parse_source(source);
    let output = resolve_module(&module);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let later_spans = spans_of(source, "later");
    // Call in `main`, function declaration, recursive call.
    assert_eq!(later_spans.len(), 3);
    let first = output.resolution.symbol_at(later_spans[0]).expect("call");
    let declaration = output
        .resolution
        .symbol_at(later_spans[1])
        .expect("declaration");
    let recursive = output
        .resolution
        .symbol_at(later_spans[2])
        .expect("recursive call");
    assert_eq!(first, declaration);
    assert_eq!(recursive, declaration);
    assert_eq!(
        output.resolution.symbols().get(declaration).map(|s| s.kind),
        Some(SymbolKind::Function)
    );

    let print_use = spans_of(source, "print")[0];
    let print_symbol = output.resolution.symbol_at(print_use).expect("print use");
    let print = output
        .resolution
        .symbols()
        .get(print_symbol)
        .expect("print symbol");
    assert_eq!(print.kind, SymbolKind::Builtin);
    assert!(print.is_print_builtin());
    assert_eq!(print.scope_depth, 1);
    assert!(print.span.is_none());
}

#[test]
fn duplicate_names_remain_errors_but_builtin_shadows_warn() {
    let duplicate_function = resolve("fn f():\n    return\nfn f():\n    return\n");
    assert!(
        codes(&duplicate_function).contains(&DiagnosticCode::DUPLICATE_NAME.as_str().to_owned())
    );

    let duplicate_test =
        resolve("test \"same\":\n    assert true\ntest \"same\":\n    assert true\n");
    assert!(codes(&duplicate_test).contains(&DiagnosticCode::DUPLICATE_NAME.as_str().to_owned()));

    // ADR-014: a user `print` is accepted with its user meaning and
    // warns once at the declaration (`W2001`), never an `E2003`.
    let redefine_print = resolve("fn print(x: int):\n    return\n");
    assert_eq!(codes(&redefine_print), vec!["W2001".to_owned()]);
    assert!(!redefine_print.has_errors());
    assert_eq!(
        redefine_print.diagnostics[0].severity,
        yom_diagnostics::Severity::Warning
    );
    assert!(redefine_print.diagnostics[0].message.contains("renaming"));

    let shadow_print = resolve("fn main():\n    if true:\n        let print = 1\n");
    assert_eq!(codes(&shadow_print), vec!["W2001".to_owned()]);
    assert!(!shadow_print.has_errors());
}

#[test]
fn tests_have_independent_scopes() {
    let output = resolve(concat!(
        "test \"one\":\n",
        "    let x = 1\n",
        "    assert x == 1\n",
        "test \"two\":\n",
        "    let x = 2\n",
        "    assert x == 2\n",
    ));
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    // Each test has its own local x, so both test bodies resolve cleanly.
    let locals = output
        .resolution
        .symbols()
        .symbols()
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Local)
        .count();
    assert_eq!(locals, 2);
}

#[test]
fn resolution_records_all_name_uses_inside_expressions() {
    let source = concat!(
        "fn f(a: int) -> int:\n",
        "    return a\n",
        "fn main():\n",
        "    let x = f(1) + f(2)\n",
        "    assert x == 3\n",
    );
    let module = parse_source(source);
    let output = resolve_module(&module);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let f_spans = spans_of(source, "f");
    assert_eq!(f_spans.len(), 3);
    let ids: Vec<_> = f_spans
        .iter()
        .map(|span| output.resolution.symbol_at(*span).expect("f symbol"))
        .collect();
    assert!(ids.iter().all(|id| *id == ids[0]));
    let x_spans = spans_of(source, "x");
    assert_eq!(x_spans.len(), 2);
    assert_eq!(
        output.resolution.symbol_at(x_spans[0]),
        output.resolution.symbol_at(x_spans[1])
    );
}

#[test]
fn len_and_to_string_fall_back_to_builtins_without_user_declarations() {
    let source = concat!(
        "fn main():\n",
        "    let values = [1, 2, 3]\n",
        "    print(len(values))\n",
        "    print(len(values))\n",
        "    print(to_string(len(values)))\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let len_spans = spans_of(source, "len");
    assert_eq!(len_spans.len(), 3);
    let ids: Vec<_> = len_spans
        .iter()
        .map(|span| output.resolution.symbol_at(*span).expect("len symbol"))
        .collect();
    assert!(ids.iter().all(|id| *id == ids[0]), "one fallback symbol");
    let symbol = output.resolution.symbols().get(ids[0]).expect("len symbol");
    assert_eq!(symbol.kind, SymbolKind::Builtin);
    assert_eq!(symbol.name, "len");
    assert!(symbol.span.is_none());
    let to_string_span = spans_of(source, "to_string")[0];
    let to_string_symbol = output
        .resolution
        .symbol_at(to_string_span)
        .expect("to_string symbol");
    assert_ne!(to_string_symbol, ids[0]);
    let to_string = output
        .resolution
        .symbols()
        .get(to_string_symbol)
        .expect("to_string symbol");
    assert_eq!(to_string.kind, SymbolKind::Builtin);
    assert_eq!(to_string.name, "to_string");
}

#[test]
fn user_len_and_to_string_declarations_win_before_and_after_use() {
    // Forward declarations: uses in main precede the declarations.
    let source = concat!(
        "fn main():\n",
        "    print(len([1, 2]))\n",
        "    print(to_string(1))\n",
        "fn len(values: [int; 2]) -> int:\n",
        "    return 2\n",
        "fn to_string(n: int) -> string:\n",
        "    return \"u\"\n",
    );
    let output = resolve(source);
    // Each hiding declaration warns once (ADR-014); neither is an error.
    assert_eq!(codes(&output), vec!["W2001".to_owned(), "W2001".to_owned()]);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    for name in ["len", "to_string"] {
        let spans = spans_of(source, name);
        assert_eq!(spans.len(), 2, "{name}");
        let use_symbol = output.resolution.symbol_at(spans[0]).expect("use");
        let decl_symbol = output.resolution.symbol_at(spans[1]).expect("declaration");
        assert_eq!(use_symbol, decl_symbol, "{name}");
        let symbol = output.resolution.symbols().get(use_symbol).expect("symbol");
        assert_eq!(symbol.kind, SymbolKind::Function, "{name}");
        assert_eq!(symbol.span, Some(spans[1]), "{name}");
    }

    // Earlier declarations win the same way.
    let source = concat!(
        "fn len(n: int) -> int:\n",
        "    return n\n",
        "fn main():\n",
        "    print(len(1))\n",
    );
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["W2001".to_owned()]);
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "len");
    assert_eq!(spans.len(), 2);
    let symbol_id = output.resolution.symbol_at(spans[1]).expect("use");
    assert_eq!(
        output.resolution.symbols().get(symbol_id).map(|s| s.kind),
        Some(SymbolKind::Function)
    );
}

#[test]
fn locals_and_parameters_named_len_or_to_string_shadow_the_fallback() {
    let source = concat!(
        "fn show(len: int, to_string: int):\n",
        "    print(len)\n",
        "    print(to_string)\n",
        "fn main():\n",
        "    let values = [1, 2, 3]\n",
        "    print(len(values))\n",
        "    if true:\n",
        "        let len = 5\n",
        "        print(len)\n",
        "    print(len(values))\n",
    );
    let output = resolve(source);
    // The `len` parameter, the `to_string` parameter and the nested
    // `len` local each warn once (ADR-014); uses warn never.
    assert_eq!(
        codes(&output),
        vec!["W2001".to_owned(), "W2001".to_owned(), "W2001".to_owned()]
    );
    assert!(!output.has_errors(), "{:?}", output.diagnostics);
    let spans = spans_of(source, "len");
    // param decl, param use, builtin call, local decl, local use, builtin call
    assert_eq!(spans.len(), 6, "{spans:?}");
    let kinds: Vec<SymbolKind> = spans
        .iter()
        .map(|span| {
            let id = output.resolution.symbol_at(*span).expect("len symbol");
            output.resolution.symbols().get(id).expect("symbol").kind
        })
        .collect();
    assert_eq!(
        kinds,
        [
            SymbolKind::Parameter,
            SymbolKind::Parameter,
            SymbolKind::Builtin,
            SymbolKind::Local,
            SymbolKind::Local,
            SymbolKind::Builtin,
        ]
    );
}

#[test]
fn forward_user_print_wins_over_the_predeclared_builtin() {
    // ADR-014 fixture shape: the use precedes the declaration, yet
    // resolves to the user function by identity, never to `print`.
    let source = concat!(
        "fn main():\n",
        "    assert print(4) == 5\n",
        "fn print(x: int) -> int:\n",
        "    return x + 1\n",
    );
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["W2001".to_owned()]);
    let spans = spans_of(source, "print");
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(output.diagnostics[0].span, Some(spans[1]));
    let use_symbol = output.resolution.symbol_at(spans[0]).expect("use");
    let decl_symbol = output.resolution.symbol_at(spans[1]).expect("declaration");
    assert_eq!(use_symbol, decl_symbol);
    let symbol = output.resolution.symbols().get(use_symbol).expect("symbol");
    assert_eq!(symbol.kind, SymbolKind::Function);
    assert!(!symbol.is_print_builtin());
}

#[test]
fn fields_methods_and_primitive_named_locals_do_not_warn() {
    let source = concat!(
        "struct Holder:\n",
        "    int: int\n",
        "    print: int\n",
        "    fn len(self) -> int:\n",
        "        return self.int\n",
        "    fn clone(self) -> int:\n",
        "        return self.print\n",
        "fn main():\n",
        "    let int = 5\n",
        "    let holder = Holder { int: 1, print: 2 }\n",
        "    print(holder.len())\n",
        "    print(holder.clone())\n",
    );
    let output = resolve(source);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn type_declarations_named_like_builtins_warn_at_the_declaration() {
    let enum_source = "enum clone:\n    Text\nfn main():\n    let x = 1\n";
    let output = resolve(enum_source);
    assert_eq!(codes(&output), vec!["W2001".to_owned()]);
    assert_eq!(
        output.diagnostics[0].span,
        Some(spans_of(enum_source, "clone")[0])
    );

    let struct_source = "struct buffer_push:\n    value: int\nfn main():\n    let x = 1\n";
    let output = resolve(struct_source);
    assert_eq!(codes(&output), vec!["W2001".to_owned()]);
    assert_eq!(
        output.diagnostics[0].span,
        Some(spans_of(struct_source, "buffer_push")[0])
    );
}

#[test]
fn duplicate_user_print_warns_once_then_reports_e2003() {
    let source = concat!(
        "fn print(x: int) -> int:\n",
        "    return x\n",
        "fn print(x: int) -> int:\n",
        "    return x\n",
        "fn main():\n",
        "    let y = 1\n",
    );
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["W2001".to_owned(), "E2003".to_owned()]);
    assert!(output.has_errors());
    let spans = spans_of(source, "print");
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(output.diagnostics[0].span, Some(spans[0]));
    assert_eq!(output.diagnostics[1].span, Some(spans[1]));
}

#[test]
fn local_len_warns_once_at_declaration_not_per_use() {
    let source = "fn main():\n    let len = 100\n    assert len + len == 200\n";
    let output = resolve(source);
    assert_eq!(codes(&output), vec!["W2001".to_owned()]);
    let spans = spans_of(source, "len");
    assert_eq!(spans.len(), 3, "{spans:?}");
    assert_eq!(output.diagnostics[0].span, Some(spans[0]));
    let decl = output.resolution.symbol_at(spans[0]).expect("decl");
    assert_eq!(output.resolution.symbol_at(spans[1]), Some(decl));
    assert_eq!(output.resolution.symbol_at(spans[2]), Some(decl));
}
