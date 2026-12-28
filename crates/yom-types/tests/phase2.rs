//! Phase 2 type-system tests: struct metadata/layout, recursive copyability,
//! implicit-copy rejection, invariants, receivers and old-capture typing.

use yom_diagnostics::DiagnosticCode;
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Layout, Type, check_module};

fn check(source: &str) -> (Vec<String>, yom_types::TypeCheckResult) {
    let file = SourceFile::new(SourceId::from_index(0), "phase2.yom", source);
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
    let checked = check_module(&parsed.module, &resolved.resolution);
    let codes = checked
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, checked)
}

fn expect_clean(source: &str) -> yom_types::TypeCheckResult {
    let (codes, checked) = check(source);
    assert!(codes.is_empty(), "expected clean check, got {codes:?}");
    checked
}

fn expect_code(source: &str, code: DiagnosticCode) {
    let (codes, _) = check(source);
    assert!(
        codes.contains(&code.as_str().to_owned()),
        "expected {} in {codes:?}",
        code.as_str()
    );
}

/// `count` structs S0..S{count-1}, each defaulting `x` to the next
/// struct's `x`; the last struct uses `last_default`.
fn chain_source(count: usize, last_default: &str) -> String {
    let mut source = String::new();
    for index in 0..count {
        source.push_str(&format!("struct S{index}:\n"));
        if index + 1 < count {
            source.push_str(&format!("    x: int = S{} {{}}.x\n", index + 1));
        } else {
            source.push_str(&format!("    x: int = {last_default}\n"));
        }
    }
    source.push_str("fn main():\n    return\n");
    source
}

/// Structs D0..D{up_to}, where each Di (i >= 1) defaults `v` to two
/// selections of D{i-1}: the classic doubling diamond.
fn diamond_structs(up_to: usize) -> String {
    let mut source = String::from("struct D0:\n    v: int = 1\n");
    for index in 1..=up_to {
        source.push_str(&format!(
            "struct D{index}:\n    v: int = D{} {{}}.v + D{} {{}}.v\n",
            index - 1,
            index - 1
        ));
    }
    source
}

/// A diamond chain (D0..D10) plus a wide struct constructed once in
/// `main`: 217 fields defaulting to `D5 {}.v`, followed by
/// `simple_fields` fields defaulting to `1`. See the module-budget test
/// for the arithmetic behind those counts.
fn budget_source(simple_fields: usize) -> String {
    let mut source = diamond_structs(10);
    source.push_str("struct Big:\n");
    for index in 0..217 {
        source.push_str(&format!("    g{index}: int = D5 {{}}.v\n"));
    }
    for index in 0..simple_fields {
        source.push_str(&format!("    f{index}: int = 1\n"));
    }
    source.push_str("fn main():\n    let d = D10 {}\n    let b = Big {}\n");
    source
}

#[test]
fn struct_and_array_layout_metadata_are_checked() {
    let checked = expect_clean(concat!(
        "struct Mixed:\n",
        "    a: u8\n",
        "    b: int\n",
        "    c: u16\n",
        "fn main():\n",
        "    let m = Mixed { a: 1, b: 2, c: 3 }\n",
        "    let xs: [int; 3] = [1, 2, 3]\n",
    ));
    let structure = checked.info.struct_by_name("Mixed").expect("Mixed");
    assert_eq!(structure.layout, Layout { size: 24, align: 8 });
    assert_eq!(structure.fields[0].offset, 0);
    assert_eq!(structure.fields[1].offset, 8);
    assert_eq!(structure.fields[2].offset, 16);
    assert!(structure.copyable);

    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(yom_types::Primitive::Int),
        length: 3,
    };
    assert_eq!(
        checked.info.layout_of(array_ty),
        Some(Layout { size: 24, align: 8 })
    );
    assert!(checked.info.is_copy_type(array_ty));
}

#[test]
fn recursive_copyability_classifies_scalars_owned_fields_and_arrays() {
    let checked = expect_clean(concat!(
        "struct Scalar:\n",
        "    x: int\n",
        "    flag: bool\n",
        "struct Owned:\n",
        "    text: string\n",
        "    point: Scalar\n",
        "struct CopyArray:\n",
        "    xs: [int; 2]\n",
        "struct OwnedArray:\n",
        "    xs: [string; 2]\n",
        "struct BufferHolder:\n",
        "    b: buffer\n",
        "fn main():\n",
        "    let s = Scalar { x: 1, flag: true }\n",
        "    let o = Owned { text: \"x\", point: s }\n",
        "    let c = CopyArray { xs: [1, 2] }\n",
        "    let a = OwnedArray { xs: [\"a\", \"b\"] }\n",
        "    let b = buffer_new()\n",
        "    let h = BufferHolder { b: b }\n",
    ));
    let scalar = checked.info.struct_by_name("Scalar").expect("Scalar");
    let owned = checked.info.struct_by_name("Owned").expect("Owned");
    let copy_array = checked.info.struct_by_name("CopyArray").expect("CopyArray");
    let owned_array = checked
        .info
        .struct_by_name("OwnedArray")
        .expect("OwnedArray");
    let buffer_holder = checked
        .info
        .struct_by_name("BufferHolder")
        .expect("BufferHolder");
    assert!(scalar.copyable);
    assert!(!owned.copyable);
    assert!(copy_array.copyable);
    assert!(!owned_array.copyable);
    assert!(!buffer_holder.copyable);

    assert!(checked.info.is_copy_type(Type::Struct(scalar.symbol)));
    assert!(!checked.info.is_copy_type(Type::Struct(owned.symbol)));
    assert!(checked.info.is_copy_type(Type::Struct(copy_array.symbol)));
    assert!(!checked.info.is_copy_type(Type::Struct(owned_array.symbol)));
    assert!(
        !checked
            .info
            .is_copy_type(Type::Struct(buffer_holder.symbol))
    );
}

#[test]
fn implicit_copy_of_non_copy_array_repeat_is_e2016() {
    expect_code(
        concat!(
            "struct Owned:\n",
            "    text: string\n",
            "fn main():\n",
            "    let xs = [\"a\"; 2]\n",
        ),
        DiagnosticCode::IMPLICIT_COPY,
    );
    expect_code(
        concat!(
            "struct Owned:\n",
            "    text: string\n",
            "fn main():\n",
            "    let s = Owned { text: \"x\" }\n",
            "    let xs = [s; 2]\n",
        ),
        DiagnosticCode::IMPLICIT_COPY,
    );
}

#[test]
fn struct_construction_and_declaration_errors_are_e2017() {
    let cases = [
        "struct P:\n    x: int\nfn main():\n    let p = P { }\n",
        "struct P:\n    x: int\nfn main():\n    let p = P { x: 1, x: 2 }\n",
        "struct P:\n    x: int\nfn main():\n    let p = P { x: 1, y: 2 }\n",
        "struct P:\n    x: int\n    x: int\nfn main():\n    let p = P { x: 1 }\n",
        "struct Node:\n    next: Node\nfn main():\n    return\n",
    ];
    for source in cases {
        expect_code(source, DiagnosticCode::STRUCT_ERROR);
    }
}

#[test]
fn struct_defaults_are_type_checked_against_their_fields() {
    expect_clean(concat!(
        "fn make() -> int:\n",
        "    return 1\n",
        "struct WithDefault:\n",
        "    x: int = make()\n",
        "    y: int = 2\n",
        "fn main():\n",
        "    let w = WithDefault { }\n",
    ));
    expect_code(
        concat!(
            "struct BadDefault:\n",
            "    x: int = true\n",
            "fn main():\n",
            "    let b = BadDefault { }\n",
        ),
        DiagnosticCode::TYPE_MISMATCH,
    );
}

#[test]
fn structure_invariants_validate_bool_purity_and_mutation_boundaries() {
    expect_clean(concat!(
        "struct Account:\n",
        "    balance: int\n",
        "    invariant self.balance >= 0\n",
        "    fn deposit(mut self, amount: int):\n",
        "        requires amount > 0\n",
        "        self.balance += amount\n",
        "fn main():\n",
        "    var a = Account { balance: 1 }\n",
        "    a.deposit(2)\n",
    ));
    expect_code(
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    invariant self.balance >= 0\n",
            "fn main():\n",
            "    var a = Account { balance: 1 }\n",
            "    a.balance = 2\n",
        ),
        DiagnosticCode::INVARIANT_MUTATION,
    );
    expect_code(
        concat!(
            "struct Bad:\n",
            "    x: int\n",
            "    invariant self.x\n",
            "fn main():\n",
            "    let b = Bad { x: 1 }\n",
        ),
        DiagnosticCode::INVALID_INVARIANT,
    );
    expect_code(
        concat!(
            "struct Bad:\n",
            "    x: int\n",
            "    invariant print(self.x)\n",
            "fn main():\n",
            "    let b = Bad { x: 1 }\n",
        ),
        DiagnosticCode::INVALID_INVARIANT,
    );
    expect_code(
        concat!(
            "fn main():\n",
            "    var i = 0\n",
            "    while i < 1:\n",
            "        invariant i\n",
            "        i += 1\n",
        ),
        DiagnosticCode::INVALID_INVARIANT,
    );
}

#[test]
fn protected_mutation_paths_reject_traversals_but_allow_checked_and_unprotected_paths() {
    let prelude = concat!(
        "struct Inner:\n",
        "    value: int\n",
        "    fn set(mut self, v: int):\n",
        "        self.value = v\n",
        "    fn get(self) -> int:\n",
        "        return self.value\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    values: [int; 2]\n",
        "    bytes: buffer\n",
        "    invariant self.inner.value >= 0\n",
        "    fn checked(mut self):\n",
        "        self.inner.value += 1\n",
        "        self.values[0] = 5\n",
        "        buffer_push(self.bytes, 9)\n",
        "    fn via_inner(mut self):\n",
        "        self.inner.set(4)\n",
        "struct Plain:\n",
        "    inner: Inner\n",
        "    values: [int; 2]\n",
        "fn main():\n",
        "    let bytes = buffer_new()\n",
        "    var outer = Outer { inner: Inner { value: 1 }, values: [1, 2], bytes: bytes }\n",
        "    var plain = Plain { inner: Inner { value: 1 }, values: [1, 2] }\n",
    );
    let rejected = [
        (
            "direct field assignment",
            "    outer.inner = Inner { value: -1 }\n",
        ),
        ("nested assignment", "    outer.inner.value = -1\n"),
        ("nested compound assignment", "    outer.inner.value -= 2\n"),
        ("indexed projection", "    outer.values[0] = -1\n"),
        ("mutating receiver", "    outer.inner.set(-1)\n"),
        ("buffer push", "    buffer_push(outer.bytes, 9)\n"),
    ];
    for (label, statement) in rejected {
        let source = format!("{prelude}{statement}");
        let (codes, _) = check(&source);
        assert_eq!(codes, vec!["E2018".to_owned()], "{label}");
    }
    let allowed = [
        ("checked mut self method", "    outer.checked()\n"),
        (
            "checked receiver through protected field",
            "    outer.via_inner()\n",
        ),
        (
            "unprotected nested assignment",
            "    plain.inner.value = -1\n",
        ),
        ("unprotected mutating receiver", "    plain.inner.set(-1)\n"),
        (
            "unprotected indexed assignment",
            "    plain.values[0] = -1\n",
        ),
        ("protected read", "    print(outer.inner.value)\n"),
        ("protected indexed read", "    print(outer.values[0])\n"),
        (
            "read-only method through protected field",
            "    print(outer.inner.get())\n",
        ),
    ];
    for (label, statement) in allowed {
        let source = format!("{prelude}{statement}");
        let (codes, _) = check(&source);
        assert!(codes.is_empty(), "{label}: {codes:?}");
    }
    // A same-typed unrelated object inside a method is not `self`.
    let (codes, _) = check(concat!(
        "struct Account:\n",
        "    balance: int\n",
        "    invariant self.balance >= 0\n",
        "    fn touch(mut self):\n",
        "        var other = Account { balance: 1 }\n",
        "        other.balance = -1\n",
        "fn main():\n",
        "    return\n",
    ));
    assert_eq!(
        codes,
        vec!["E2018".to_owned()],
        "same-typed unrelated object"
    );
}

#[test]
fn read_only_borrow_rejects_buffer_push_but_allows_reads_and_owned_buffers() {
    let rejected = [
        (
            "direct parameter",
            concat!(
                "fn observe(b: buffer):\n",
                "    buffer_push(b, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "projected parameter field",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn observe(holder: Holder):\n",
                "    buffer_push(holder.bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "indexed parameter field",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn observe(holders: [Holder; 1]):\n",
                "    buffer_push(holders[0].bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "indexed parameter buffer",
            concat!(
                "fn observe(buffers: [buffer; 1]):\n",
                "    buffer_push(buffers[0], 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "read-only self field",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "    fn bad(self):\n",
                "        buffer_push(self.bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "read-only self on invariant-bearing struct",
            concat!(
                "struct Guarded:\n",
                "    bytes: buffer\n",
                "    n: int\n",
                "    invariant self.n >= 0\n",
                "    fn bad(self):\n",
                "        buffer_push(self.bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
    ];
    for (label, source) in rejected {
        let (codes, _) = check(source);
        assert_eq!(codes, vec!["E2004".to_owned()], "{label}");
    }
    // The diagnostic spans the whole first argument path.
    let projected = concat!(
        "struct Holder:\n",
        "    bytes: buffer\n",
        "fn observe(holder: Holder):\n",
        "    buffer_push(holder.bytes, 9)\n",
        "fn main():\n",
        "    return\n",
    );
    let (_, checked) = check(projected);
    let span = checked.diagnostics[0].span.expect("E2004 span");
    assert_eq!(&projected[span.start()..span.end()], "holder.bytes");

    // A protected traversal keeps E2018 precedence over E2004 for the
    // same path, even when the root is also a read-only parameter.
    let (codes, _) = check(concat!(
        "struct Guarded:\n",
        "    bytes: buffer\n",
        "    n: int\n",
        "    invariant self.n >= 0\n",
        "fn observe(guarded: Guarded):\n",
        "    buffer_push(guarded.bytes, 9)\n",
        "fn main():\n",
        "    return\n",
    ));
    assert_eq!(codes, vec!["E2018".to_owned()], "protected precedence");

    let allowed = [
        (
            "reads through a read-only parameter",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn observe(b: buffer) -> int:\n",
                "    return buffer_len(b)\n",
                "fn first(b: buffer) -> u8:\n",
                "    return buffer_get(b, 0)\n",
                "fn observe_holder(holder: Holder) -> int:\n",
                "    return buffer_len(holder.bytes)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "owned let buffer and its clone",
            concat!(
                "fn main():\n",
                "    let b = buffer_new()\n",
                "    buffer_push(b, 9)\n",
                "    let c = clone(b)\n",
                "    buffer_push(c, 10)\n",
            ),
        ),
        (
            "clone of a read-only parameter",
            concat!(
                "fn grow(b: buffer):\n",
                "    let c = clone(b)\n",
                "    buffer_push(c, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "direct clone result",
            concat!(
                "fn grow(b: buffer):\n",
                "    buffer_push(clone(b), 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "owned projected let field",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn main():\n",
                "    let bytes = buffer_new()\n",
                "    let h = Holder { bytes: bytes }\n",
                "    buffer_push(h.bytes, 9)\n",
            ),
        ),
        (
            "fresh buffer_new result",
            concat!("fn main():\n", "    buffer_push(buffer_new(), 9)\n",),
        ),
        (
            "mut self field",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "    fn append(mut self):\n",
                "        buffer_push(self.bytes, 9)\n",
                "fn main():\n",
                "    let bytes = buffer_new()\n",
                "    var h = Holder { bytes: bytes }\n",
                "    h.append()\n",
            ),
        ),
    ];
    for (label, source) in allowed {
        let (codes, _) = check(source);
        assert!(codes.is_empty(), "{label}: {codes:?}");
    }

    // Malformed calls keep only their original diagnostics: no E2004 (or
    // E2018) is added when the arity is wrong or the buffer argument does
    // not have type `buffer`.
    let malformed = [
        (
            "missing byte argument",
            concat!(
                "fn observe(b: buffer):\n",
                "    buffer_push(b)\n",
                "fn main():\n",
                "    return\n",
            ),
            "E2010",
        ),
        (
            "extra argument",
            concat!(
                "fn observe(b: buffer):\n",
                "    buffer_push(b, 9, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
            "E2010",
        ),
        (
            "non-buffer parameter",
            concat!(
                "fn observe(n: int):\n",
                "    buffer_push(n, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
            "E2005",
        ),
        (
            "protected path with wrong arity",
            concat!(
                "struct Guarded:\n",
                "    bytes: buffer\n",
                "    n: int\n",
                "    invariant self.n >= 0\n",
                "fn observe(guarded: Guarded):\n",
                "    buffer_push(guarded.bytes)\n",
                "fn main():\n",
                "    return\n",
            ),
            "E2010",
        ),
    ];
    for (label, source, code) in malformed {
        let (codes, _) = check(source);
        assert_eq!(codes, vec![code.to_owned()], "{label}");
    }
}

#[test]
fn effective_purity_rejects_impure_defaults_in_structure_and_loop_invariants() {
    let prelude = concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "struct Flag:\n",
        "    ok: bool = effect()\n",
    );
    // Structure invariant: constructing `Flag {}` inside the invariant
    // would evaluate the effectful default, reported at the default's
    // own call span.
    let structure = format!(
        "{prelude}struct Guard:\n    flag: Flag\n    invariant Flag {{}}.ok\nfn main():\n    return\n"
    );
    let (codes, checked) = check(&structure);
    assert_eq!(
        codes,
        vec![DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()]
    );
    let span = checked.diagnostics[0].span.expect("purity span");
    assert_eq!(&structure[span.start()..span.end()], "effect()");

    // Loop invariant: same effective call, same E2020 code.
    let loop_invariant = format!(
        "{prelude}fn main():\n    var i = 0\n    while i < 1:\n        invariant Flag {{}}.ok\n        i += 1\n"
    );
    let (codes, _) = check(&loop_invariant);
    assert_eq!(
        codes,
        vec![DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()]
    );

    // Overriding the field in the invariant's literal selects no default.
    expect_clean(&format!(
        "{prelude}fn main():\n    var i = 0\n    while i < 1:\n        invariant Flag {{ ok: true }}.ok\n        i += 1\n"
    ));
}

#[test]
fn cyclic_selected_defaults_are_e2017() {
    // Direct self-selection: `S.x` defaults to a fresh `S {}` member, and
    // that literal omits `x`, selecting the same default again. The
    // diagnostic points at the selecting literal inside the default.
    let source = concat!(
        "struct S:\n",
        "    x: int = S {}.x\n",
        "fn main():\n",
        "    let s = S {}\n",
    );
    let (codes, checked) = check(source);
    assert_eq!(codes, vec!["E2017".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("`S.x` -> `S.x`"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("cycle span");
    assert_eq!(&source[span.start()..span.end()], "S {}");

    // Indirect cycle, diagnosed even though the struct is never
    // constructed: every declared default is checked.
    let (codes, checked) = check(concat!(
        "struct A:\n",
        "    x: int = B {}.x\n",
        "struct B:\n",
        "    x: int = A {}.x\n",
        "fn main():\n",
        "    return\n",
    ));
    assert_eq!(codes, vec!["E2017".to_owned()]);
    assert!(
        checked.diagnostics[0]
            .message
            .contains("`A.x` -> `B.x` -> `A.x`"),
        "{}",
        checked.diagnostics[0].message
    );

    // A literal inside a call argument still selects the default being
    // evaluated, so the cycle is through the argument, not the callee.
    let (codes, _) = check(concat!(
        "fn identity(v: int) -> int:\n",
        "    return v\n",
        "struct S:\n",
        "    x: int = identity(S {}.x)\n",
        "fn main():\n",
        "    let s = S {}\n",
    ));
    assert_eq!(codes, vec!["E2017".to_owned()], "call-argument cycle");

    // A literal inside an explicit field value likewise selects defaults:
    // `A.x` builds `Wrap { s: S {} }`, selecting `S.x`, which selects
    // `A.x` again.
    let (codes, _) = check(concat!(
        "struct Wrap:\n",
        "    s: S\n",
        "struct S:\n",
        "    x: int = A {}.x\n",
        "struct A:\n",
        "    x: int = Wrap { s: S {} }.s.x\n",
        "fn main():\n",
        "    return\n",
    ));
    assert_eq!(codes, vec!["E2017".to_owned()], "explicit-value cycle");
}

#[test]
fn explicit_shared_and_runtime_call_defaults_are_not_cycles() {
    // Explicit termination: the inner literal supplies `x`, so evaluating
    // the default never re-selects it.
    expect_clean(concat!(
        "struct S:\n",
        "    x: int = S { x: 1 }.x\n",
        "fn main():\n",
        "    let s = S {}\n",
    ));

    // Distinct fields of the same struct: `a` selects the other field's
    // terminating default, not itself.
    expect_clean(concat!(
        "struct Flag:\n",
        "    a: int = Flag { a: 1 }.b\n",
        "    b: int = 2\n",
        "fn main():\n",
        "    let f = Flag {}\n",
    ));

    // Shared acyclic selections: `Leaf.v` is selected through both `Mid`
    // wrappers and twice in one expression, but every selection finishes
    // before the next begins, so repetition is not a cycle.
    expect_clean(concat!(
        "struct Leaf:\n",
        "    v: int = 1\n",
        "struct Mid:\n",
        "    leaf: Leaf = Leaf {}\n",
        "struct Top:\n",
        "    left: Mid = Mid {}\n",
        "    right: Mid = Mid {}\n",
        "    total: int = Leaf {}.v + Leaf {}.v\n",
        "fn main():\n",
        "    let top = Top {}\n",
        "    print(top.total)\n",
    ));

    // Ordinary runtime calls are not followed into callee bodies: `make`
    // constructs an `S`, but that is call recursion decided at runtime,
    // not a compile-time default-expansion cycle.
    expect_clean(concat!(
        "struct S:\n",
        "    x: int = make()\n",
        "fn make() -> int:\n",
        "    return S {}.x\n",
        "fn main():\n",
        "    return\n",
    ));
}

#[test]
fn deep_default_chains_are_bounded_without_recursion() {
    // Acyclic 5000-field chain: the expanded path depth budget rejects
    // it at the head field's selecting literal.
    let source = chain_source(5000, "1");
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()], "acyclic chain");
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("depth"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("depth span");
    assert_eq!(&source[span.start()..span.end()], "S1 {}");

    // The same chain closing back to S0 is a cycle discovered
    // iteratively; its displayed path is truncated to a few names.
    let source = chain_source(5000, "S0 {}.x");
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()], "cyclic chain");
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("`S0.x` -> `S1.x`"),
        "{}",
        diagnostic.message
    );
    assert!(diagnostic.message.contains("..."), "{}", diagnostic.message);
    assert!(
        diagnostic.message.contains("`S4999.x` -> `S0.x`"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("cycle span");
    assert_eq!(&source[span.start()..span.end()], "S0 {}");

    // A self-edge at the end of a long chain is likewise one bounded
    // diagnostic at the last literal.
    let source = chain_source(5000, "S4999 {}.x");
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()], "self-edge chain");
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("`S4999.x` -> `S4999.x`"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("self-edge span");
    assert_eq!(&source[span.start()..span.end()], "S4999 {}");
}

#[test]
fn dense_self_selecting_defaults_report_one_e2017() {
    // Every field of a 256-field struct defaults through a literal that
    // omits all fields. Lazy selection reports the first field's
    // self-selection once, without materializing the dense graph.
    let mut source = String::from("struct Dense:\n");
    for index in 0..256 {
        source.push_str(&format!("    f{index}: int = Dense {{}}.f0\n"));
    }
    source.push_str("fn main():\n    return\n");
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("`Dense.f0` -> `Dense.f0`"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("dense cycle span");
    assert_eq!(&source[span.start()..span.end()], "Dense {}");
}

#[test]
fn default_expansion_depth_boundary_is_128() {
    // Each chain level contributes Member + StructLit (2 nodes); the leaf
    // `-1` contributes 2. With 64 structs the head default's expanded
    // path is exactly 128 nodes and checks cleanly.
    expect_clean(&chain_source(64, "-1"));

    // One extra unary node at the head makes the same path 129 nodes.
    let source =
        chain_source(64, "-1").replacen("    x: int = S1 {}.x\n", "    x: int = -S1 {}.x\n", 1);
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("depth"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("depth boundary span");
    assert_eq!(&source[span.start()..span.end()], "S1 {}");
}

#[test]
fn default_expansion_module_budget_boundary_is_100000() {
    // Arithmetic under the occurrence-counting rule, using expanded
    // default sizes S0..S5 = 1, 7, 19, 43, 91, 187 for the diamond
    // chain: the D0..D10 defaults plus the `D10 {}` use in main total
    // 18315 introduced nodes. Each `D5 {}.v` field of `Big` contributes
    // 187 (its own default's selection) + 189 (its expanded size when
    // `Big {}` selects it) = 376, so 217 such fields contribute 81592.
    // Each `1` field contributes exactly 1 via `Big {}` in main.
    // 18315 + 81592 + 93 = 100000 exactly; one more simple field is
    // 100001 and is rejected at the `Big {}` literal.
    expect_clean(&budget_source(93));

    let source = budget_source(94);
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("size") && diagnostic.message.contains("100000"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("budget span");
    assert_eq!(&source[span.start()..span.end()], "Big {}");
}

#[test]
fn surrounding_expression_nodes_count_toward_expansion_depth() {
    // The chain head's own expanded path is 99 nodes, within budget, but
    // a use site wrapped in 30 unary nodes puts the expanded path of the
    // whole surrounding expression over 128.
    let main = format!("fn main():\n    let x = {}S0 {{}}.x\n", "- ".repeat(30));
    let source = chain_source(50, "1").replace("fn main():\n    return\n", &main);
    let (codes, checked) = check(&source);
    assert_eq!(codes, vec!["E2017".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("depth"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("surrounding depth span");
    assert_eq!(&source[span.start()..span.end()], "S0 {}");
}

#[test]
fn within_budget_deep_chain_still_reports_purity() {
    // A 40-level chain whose leaf default calls a function is within
    // both budgets, so predicate purity inspection still runs (and
    // reports the hidden call exactly once) instead of being skipped.
    let with_check = chain_source(40, "effect()").replacen(
        "fn main():\n    return\n",
        concat!(
            "fn check() -> bool:\n",
            "    requires S0 {}.x == 0\n",
            "    return true\n",
            "fn main():\n",
            "    return\n",
        ),
        1,
    );
    let source = format!("fn effect() -> int:\n    print(42)\n    return 0\n{with_check}");
    let (codes, _) = check(&source);
    assert_eq!(
        codes,
        vec![DiagnosticCode::CONTRACT_NOT_PURE.as_str().to_owned()]
    );
}

#[test]
fn cyclic_defaults_in_predicates_terminate_with_layout_errors() {
    // Default expansion is bounded along a path: A -> B -> A stops instead
    // of recursing forever, and reports E2017 (the by-value layout cycle
    // and the cyclic selected defaults share the struct-error code).
    expect_code(
        concat!(
            "struct A:\n",
            "    ok: bool = true\n",
            "    b: B = B {}\n",
            "struct B:\n",
            "    a: A = A {}\n",
            "fn check() -> bool:\n",
            "    requires A {}.ok\n",
            "    return true\n",
            "fn main():\n",
            "    return\n",
        ),
        DiagnosticCode::STRUCT_ERROR,
    );
}

#[test]
fn same_struct_distinct_field_reentry_is_effectively_impure_in_invariants() {
    // The P2.21 probe in invariant contexts: `Flag { b: true }.a` selects
    // the `a` default, whose fresh `Flag { a: true }` selects the other
    // field's effectful default.
    let prelude = concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "struct Flag:\n",
        "    a: bool = Flag { a: true }.b\n",
        "    b: bool = effect()\n",
    );

    let structure = format!(
        "{prelude}struct Guard:\n    flag: Flag\n    invariant Flag {{ b: true }}.a\nfn main():\n    return\n"
    );
    let (codes, checked) = check(&structure);
    assert_eq!(
        codes,
        vec![DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()]
    );
    let span = checked.diagnostics[0].span.expect("purity span");
    assert_eq!(&structure[span.start()..span.end()], "effect()");

    let loop_invariant = format!(
        "{prelude}fn main():\n    var i = 0\n    while i < 1:\n        invariant Flag {{ b: true }}.a\n        i += 1\n"
    );
    let (codes, _) = check(&loop_invariant);
    assert_eq!(
        codes,
        vec![DiagnosticCode::INVALID_INVARIANT.as_str().to_owned()]
    );

    // Pure terminating override in a loop invariant is clean.
    expect_clean(concat!(
        "struct Flag:\n",
        "    a: bool = Flag { a: true }.b\n",
        "    b: bool = true\n",
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 1:\n",
        "        invariant Flag { b: true }.a\n",
        "        i += 1\n",
    ));
}

#[test]
fn method_receivers_require_mut_for_mutation_and_check_call_sites() {
    expect_clean(concat!(
        "struct Counter:\n",
        "    value: int\n",
        "    fn read(self) -> int:\n",
        "        return self.value\n",
        "    fn bump(mut self):\n",
        "        self.value += 1\n",
        "fn main():\n",
        "    var c = Counter { value: 1 }\n",
        "    c.bump()\n",
        "    let r = c.read()\n",
    ));
    expect_code(
        concat!(
            "struct Counter:\n",
            "    value: int\n",
            "    fn bad(self):\n",
            "        self.value = 2\n",
            "fn main():\n",
            "    let c = Counter { value: 1 }\n",
        ),
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
    expect_code(
        concat!(
            "struct Counter:\n",
            "    value: int\n",
            "    fn bump(mut self):\n",
            "        self.value += 1\n",
            "fn main():\n",
            "    let c = Counter { value: 1 }\n",
            "    c.bump()\n",
        ),
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
    );
}

#[test]
fn old_capture_typing_accepts_scalar_projections_and_rejects_owned_or_calls() {
    expect_clean(concat!(
        "struct Account:\n",
        "    balance: int\n",
        "    fn deposit(mut self, amount: int):\n",
        "        requires amount > 0\n",
        "        ensures self.balance == old(self.balance) + amount\n",
        "        self.balance += amount\n",
        "fn main():\n",
        "    var a = Account { balance: 1 }\n",
        "    a.deposit(2)\n",
    ));
    let invalid = [
        "fn f(x: int) -> bool:\n    requires old(x) > 0\n    return true\n",
        "fn f(s: string) -> bool:\n    ensures old(s) == \"\"\n    return true\n",
        "fn f(x: int) -> bool:\n    ensures old(x + 1) == 2\n    return true\n",
        "fn f(x: int) -> bool:\n    ensures old(old(x)) == x\n    return true\n",
        "fn helper(x: int) -> int:\n    return x\nfn f(x: int) -> bool:\n    ensures old(helper(x)) == x\n    return true\n",
        "fn f(x: int) -> int:\n    ensures result == old(result)\n    return x\n",
    ];
    for source in invalid {
        expect_code(source, DiagnosticCode::INVALID_OLD_CAPTURE);
    }
}

#[test]
fn array_element_types_are_restricted_to_primitives_and_structs() {
    expect_code(
        "fn main():\n    let xs: [[int; 2]; 2] = [[1, 2], [3, 4]]\n",
        DiagnosticCode::UNKNOWN_TYPE,
    );
    expect_clean(concat!(
        "struct P:\n",
        "    x: int\n",
        "fn main():\n",
        "    let ps: [P; 1] = [P { x: 1 }]\n",
        "    let empty: [int; 0] = []\n",
    ));
}

#[test]
fn oversized_array_and_aggregate_layouts_are_user_errors() {
    let huge = "18446744073709551615";
    for source in [
        format!("fn main():\n    var xs: [int; {huge}]\n"),
        format!("fn main():\n    let xs = [1; {huge}]\n"),
        format!("struct Big:\n    a: [u8; {huge}]\n    b: u8\nfn main():\n    return\n"),
    ] {
        let (codes, checked) = check(&source);
        assert!(
            codes.iter().any(|code| code == "E2008" || code == "E2017"),
            "expected user layout error for source:\n{source}\ncodes: {codes:?}"
        );
        assert!(!checked.diagnostics.is_empty());
    }

    // Five 16 MiB array fields exceed the 64 MiB aggregate byte limit; this
    // must report a layout error, not a recursive-cycle diagnostic, and must
    // not panic in either debug or release builds.
    let fields: String = (0..5)
        .map(|index| format!("    f{index}: [Inner; 1048576]\n"))
        .collect();
    let aggregate = format!(
        "struct Inner:\n    a: int\n    b: int\nstruct Big:\n{fields}fn main():\n    return\n"
    );
    let (codes, checked) = check(&aggregate);
    assert!(
        codes.contains(&DiagnosticCode::STRUCT_ERROR.as_str().to_owned()),
        "codes: {codes:?}"
    );
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.contains("cycle")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn clone_of_void_and_duplicate_mismatch_diagnostics_are_fixed() {
    let (codes, _) = check("fn main():\n    let x = clone(print(1))\n");
    assert_eq!(codes, vec!["E2005".to_owned()]);

    let (codes, checked) = check(concat!(
        "struct P:\n",
        "    x: int\n",
        "struct Q:\n",
        "    y: int\n",
        "fn main():\n",
        "    let p: Q = P { x: 1 }\n",
    ));
    assert_eq!(codes, vec!["E2005".to_owned()]);
    let message = &checked.diagnostics[0].message;
    assert!(
        message.contains("`Q`") && message.contains("`P`") && !message.contains("struct#"),
        "{message}"
    );

    let (codes, _) = check("fn main():\n    let xs: [int; 3] = [1, 2]\n");
    assert_eq!(codes, vec!["E2005".to_owned()]);

    let (codes, _) = check("fn main():\n    let x: [int; 2] = [1; 3]\n");
    assert_eq!(codes, vec!["E2005".to_owned()]);

    let (codes, checked) = check(concat!(
        "struct P:\n",
        "    x: int\n",
        "fn main():\n",
        "    let p = P { x: 1 }\n",
        "    print(p)\n",
    ));
    assert!(
        codes.contains(&DiagnosticCode::INVALID_CALL.as_str().to_owned()),
        "{codes:?}"
    );
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("`P`")),
        "{:?}",
        checked.diagnostics
    );
    assert!(
        checked
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.contains("struct#")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn overlapping_borrowed_projections_are_e2021_and_safe_controls_check_clean() {
    let prelude = concat!(
        "struct Inner:\n",
        "    n: int\n",
        "    s: string\n",
        "    fn replace(mut self) -> int:\n",
        "        self.n = 99\n",
        "        return 7\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    s: string\n",
        "    bytes: buffer\n",
        "    fn replace(mut self) -> int:\n",
        "        self.inner = Inner { n: 99, s: \"new\" }\n",
        "        return 7\n",
        "    fn replace_s(mut self) -> string:\n",
        "        self.s = \"new\"\n",
        "        return \"new\"\n",
        "    fn replace_byte(mut self) -> u8:\n",
        "        return 66\n",
        "fn combine(inner: Inner, extra: int) -> int:\n",
        "    return inner.n + extra\n",
        "fn make() -> Outer:\n",
        "    let bytes = buffer_new()\n",
        "    return Outer { inner: Inner { n: 1, s: \"old\" }, s: \"old\", bytes: bytes }\n",
    );
    // The R1 canonical case: exactly one E2021, at the mutating call,
    // with the still-live target projection as a related location.
    let canonical =
        format!("{prelude}fn main():\n    var o = make()\n    o.inner.n = o.replace()\n");
    let (codes, checked) = check(&canonical);
    assert_eq!(codes, vec!["E2021".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    assert!(
        diagnostic.message.contains("still in use"),
        "{}",
        diagnostic.message
    );
    let span = diagnostic.span.expect("E2021 span");
    assert_eq!(&canonical[span.start()..span.end()], "o.replace()");
    let related_span = diagnostic.related[0].span.expect("related held span");
    assert_eq!(
        &canonical[related_span.start()..related_span.end()],
        "o.inner"
    );

    for statement in [
        "    print(combine(o.inner, o.replace()))\n",
        "    print(o.s == o.replace_s())\n",
        "    buffer_push(o.bytes, o.replace_byte())\n",
    ] {
        let (codes, _) = check(&format!(
            "{prelude}fn main():\n    var o = make()\n{statement}"
        ));
        assert!(
            codes.contains(&"E2021".to_owned()),
            "{statement:?} -> {codes:?}"
        );
    }

    // Safe controls: scalar target reads, compound assignment, read-read
    // arguments, clones, disjoint roots, a mutating receiver with no
    // overlapping hold, and buffer push with a scalar read.
    for statement in [
        "    o.inner.n = o.inner.n + 1\n",
        "    o.inner.n += o.inner.n\n",
        "    print(combine(o.inner, o.inner.n))\n",
        "    print(combine(clone(o.inner), o.replace()))\n",
        "    print(o.inner.replace())\n",
        "    print(o.inner.n + o.replace())\n",
    ] {
        expect_clean(&format!(
            "{prelude}fn main():\n    var o = make()\n{statement}"
        ));
    }
    expect_clean(&format!(
        "{prelude}fn main():\n    var o = make()\n    var p = make()\n    print(combine(p.inner, o.replace()))\n    buffer_push(o.bytes, 65)\n    print(buffer_len(o.bytes))\n"
    ));

    // The same whole-root rule applies with `self` as the root inside a
    // method body.
    let (codes, _) = check(concat!(
        "struct Inner:\n",
        "    n: int\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    fn replace(mut self) -> int:\n",
        "        self.inner = Inner { n: 99 }\n",
        "        return 7\n",
        "    fn combine_mine(mut self) -> int:\n",
        "        return combine(self.inner, self.replace())\n",
        "fn combine(inner: Inner, extra: int) -> int:\n",
        "    return inner.n + extra\n",
        "fn main():\n",
        "    var o = Outer { inner: Inner { n: 1 } }\n",
        "    print(o.combine_mine())\n",
    ));
    assert_eq!(codes, vec!["E2021".to_owned()]);
}

#[test]
fn mutating_call_boundary_against_projection_arguments_is_e2021() {
    // The mutating call itself is the mutation point: arguments are
    // evaluated into borrowed temporaries before the callee replaces
    // part of the receiver root. Root and projection receivers, over
    // struct, array, string and buffer fields, are all rejected with
    // exactly one E2021 at the call, related to the projection argument.
    let prelude = concat!(
        "struct Inner:\n",
        "    n: int\n",
        "    s: string\n",
        "    fn bump(mut self, amount: int) -> int:\n",
        "        self.n += amount\n",
        "        return self.n\n",
        "    fn checked(mut self) -> int:\n",
        "        self.n += 1\n",
        "        return self.n\n",
        "    fn set_s_len(mut self, s: string) -> int:\n",
        "        self.s = \"new\"\n",
        "        return string_len(s)\n",
        "    fn replace_with(mut self, other: Inner) -> int:\n",
        "        self.n = other.n\n",
        "        self.s = clone(other.s)\n",
        "        return 7\n",
        "    fn read_inner(self, other: Inner) -> int:\n",
        "        return self.n + other.n\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    s: string\n",
        "    xs: [Inner; 2]\n",
        "    bytes: buffer\n",
        "    fn replace_with(mut self, other: Inner) -> int:\n",
        "        self.inner = clone(other)\n",
        "        return 7\n",
        "    fn replace_xs(mut self, xs: [Inner; 2]) -> int:\n",
        "        self.xs = clone(xs)\n",
        "        return 7\n",
        "    fn replace_bytes(mut self, b: buffer) -> int:\n",
        "        self.bytes = clone(b)\n",
        "        return 7\n",
        "    fn set_s(mut self, s: string) -> int:\n",
        "        self.s = \"new\"\n",
        "        return string_len(s)\n",
        "fn make() -> Outer:\n",
        "    let bytes = buffer_new()\n",
        "    return Outer { inner: Inner { n: 1, s: \"old\" }, s: \"old\", xs: [Inner { n: 3, s: \"old\" }, Inner { n: 4, s: \"old\" }], bytes: bytes }\n",
    );
    let canonical =
        format!("{prelude}fn main():\n    var o = make()\n    print(o.replace_with(o.inner))\n");
    let (codes, checked) = check(&canonical);
    assert_eq!(codes, vec!["E2021".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    let span = diagnostic.span.expect("E2021 span");
    assert_eq!(
        &canonical[span.start()..span.end()],
        "o.replace_with(o.inner)"
    );
    let related_span = diagnostic.related[0].span.expect("related held span");
    assert_eq!(
        &canonical[related_span.start()..related_span.end()],
        "o.inner"
    );

    let projection = format!(
        "{prelude}fn main():\n    var o = make()\n    print(o.inner.set_s_len(o.inner.s))\n"
    );
    let (codes, checked) = check(&projection);
    assert_eq!(codes, vec!["E2021".to_owned()]);
    let diagnostic = &checked.diagnostics[0];
    let span = diagnostic.span.expect("E2021 span");
    assert_eq!(
        &projection[span.start()..span.end()],
        "o.inner.set_s_len(o.inner.s)"
    );
    let related_span = diagnostic.related[0].span.expect("related held span");
    assert_eq!(
        &projection[related_span.start()..related_span.end()],
        "o.inner.s"
    );

    for statement in [
        "    print(o.replace_xs(o.xs))\n",
        "    print(o.replace_bytes(o.bytes))\n",
        "    print(o.set_s(o.s))\n",
        "    print(o.inner.replace_with(o.inner))\n",
        "    print(o.xs[0].set_s_len(o.xs[0].s))\n",
    ] {
        let (codes, _) = check(&format!(
            "{prelude}fn main():\n    var o = make()\n{statement}"
        ));
        assert_eq!(codes, vec!["E2021".to_owned()], "{statement:?}");
    }

    // Safe controls: scalar projection arguments complete at load,
    // clones are fresh owned values, read-only receivers never mutate,
    // disjoint roots do not match, and a receiver-only mutating call
    // has no overlapping hold.
    for statement in [
        "    print(o.inner.bump(o.inner.n))\n",
        "    print(o.replace_with(clone(o.inner)))\n",
        "    print(o.set_s(clone(o.s)))\n",
        "    print(o.inner.read_inner(o.inner))\n",
        "    print(o.inner.checked())\n",
    ] {
        expect_clean(&format!(
            "{prelude}fn main():\n    var o = make()\n{statement}"
        ));
    }
    expect_clean(&format!(
        "{prelude}fn main():\n    var o = make()\n    var p = make()\n    print(o.replace_with(p.inner))\n"
    ));

    // The boundary rule applies with `self` as the root inside a method.
    let (codes, _) = check(concat!(
        "struct Inner:\n",
        "    n: int\n",
        "    s: string\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    fn replace_with(mut self, other: Inner) -> int:\n",
        "        self.inner = clone(other)\n",
        "        return 7\n",
        "    fn mine(mut self) -> int:\n",
        "        return self.replace_with(self.inner)\n",
        "fn main():\n",
        "    var o = Outer { inner: Inner { n: 1, s: \"old\" } }\n",
        "    print(o.mine())\n",
    ));
    assert_eq!(codes, vec!["E2021".to_owned()]);
}
