//! Protocol trait checks (ADR-032 Stage 4).

use std::fs;
use std::process::Command;

use yom_diagnostics::{DiagnosticCode, Severity};
use yom_driver::build_file;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{TypeCheckResult, check_module};

fn checked(source: &str) -> TypeCheckResult {
    let file = SourceFile::new(SourceId::from_index(0), "protocol.yom", source);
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

fn codes(result: &TypeCheckResult) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn run_parity(label: &str, source: &str) -> String {
    let file = SourceFile::new(SourceId::from_index(0), "protocol.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let mut module =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    yom_hir::monomorphize(&mut module).unwrap();
    let mir = yom_mir::lower_module(&module).unwrap();
    let errors = yom_ownership::validate_module(&mir);
    assert!(errors.is_empty(), "{errors:?}");
    let verified = yom_mir::verify_module(&mir).unwrap();
    let interpreted = Interpreter::new().run_main(&verified);
    assert!(matches!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 }
    ));

    let dir = std::env::temp_dir().join(format!("yom-protocols-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    let exe = dir.join(if cfg!(windows) { "out.exe" } else { "out" });
    fs::write(&path, source).unwrap();
    let build = build_file(&path, &exe);
    assert!(!build.has_errors(), "{:?}", build.diagnostics);
    let output = Command::new(&exe).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, interpreted.stdout.as_bytes());
    assert!(output.stderr.is_empty());
    let _ = fs::remove_dir_all(dir);
    interpreted.stdout
}

#[test]
fn equatable_user_impl_works_concrete_and_through_a_bound() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int\n",
        "impl Equatable for Point:\n",
        "    fn equals(self, other: Point) -> bool:\n",
        "        return self.x == other.x and self.y == other.y\n",
        "fn same[T: Equatable](a: T, b: T) -> bool:\n",
        "    return a.equals(b)\n",
        "fn main():\n",
        "    let a = Point { x: 1, y: 2 }\n",
        "    let b = Point { x: 1, y: 2 }\n",
        "    let c = Point { x: 2, y: 1 }\n",
        "    print(a.equals(b))\n",
        "    print(same(a, c))\n",
        "    print(same(a, b))\n",
    );
    assert_eq!(run_parity("equatable_user", source), "true\nfalse\ntrue\n");
}

#[test]
fn primitive_protocol_operations_work_concrete_and_through_bounds() {
    let source = concat!(
        "fn same[T: Equatable](a: T, b: T) -> bool:\n",
        "    return a.equals(b)\n",
        "fn with_hash[T: Hashable](a: T, b: T) -> bool:\n",
        "    return a.equals(b)\n",
        "fn hash_of[T: Hashable](x: T) -> int:\n",
        "    return x.hash()\n",
        "fn ordered[T: Ordered](a: T, b: T) -> bool:\n",
        "    return a.less_than(b)\n",
        "fn text[T: Display](x: T) -> string:\n",
        "    return x.to_text()\n",
        "fn main():\n",
        "    print(same(4, 4))\n",
        "    print(same(true, false))\n",
        "    print(same(\"abc\", \"abc\"))\n",
        "    print(with_hash(7, 7))\n",
        "    print(hash_of(7))\n",
        "    print(ordered(2, 3))\n",
        "    print(ordered(\"apple\", \"banana\"))\n",
        "    print(ordered(\"z\", \"aa\"))\n",
        "    print(4.to_text())\n",
        "    print(true.to_text())\n",
        "    print(\"hi\".to_text())\n",
        "    let f = 1.5\n",
        "    print(f.to_text())\n",
        "    print(text(42))\n",
        "    print(text(\"ok\"))\n",
    );
    assert_eq!(
        run_parity("primitive_protocols", source),
        "true\nfalse\ntrue\ntrue\n7\ntrue\ntrue\nfalse\n4\ntrue\nhi\n1.5\n42\nok\n"
    );
}

#[test]
fn primitive_hashes_are_deterministic_and_content_based() {
    let source = concat!(
        "fn hash_of[T: Hashable](x: T) -> int:\n",
        "    return x.hash()\n",
        "fn main():\n",
        "    print(hash_of(7))\n",
        "    print(hash_of(true))\n",
        "    print(hash_of(false))\n",
        "    let a = \"abc\"\n",
        "    let b = \"abc\"\n",
        "    print(hash_of(a) == hash_of(b))\n",
        "    print(hash_of(a))\n",
    );
    assert_eq!(
        run_parity("primitive_hashes", source),
        "7\n1\n0\ntrue\n-1792535898324117685\n"
    );
}

#[test]
fn display_user_impl_does_not_consume_receiver() {
    let source = concat!(
        "struct Tag:\n",
        "    name: string\n",
        "    n: int\n",
        "impl Display for Tag:\n",
        "    fn to_text(self) -> string:\n",
        "        return self.name + to_string(self.n)\n",
        "fn main():\n",
        "    let t = Tag { name: \"item\", n: 7 }\n",
        "    print(t)\n",
        "    print(to_string(t))\n",
        "    let owned = t.to_text()\n",
        "    print(owned)\n",
        "    print(t.name)\n",
    );
    assert_eq!(
        run_parity("display_user", source),
        "item7\nitem7\nitem7\nitem\n"
    );
}

#[test]
fn protocol_supertraits_require_base_implementations() {
    let missing = checked(concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Hashable for S:\n",
        "    fn hash(self) -> int:\n",
        "        return self.n\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(codes(&missing), ["E2029"], "{:?}", missing.diagnostics);
    assert!(
        missing.diagnostics[0].message.contains("Equatable"),
        "{:?}",
        missing.diagnostics
    );
    let valid = concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Equatable for S:\n",
        "    fn equals(self, other: S) -> bool:\n",
        "        return self.n == other.n\n",
        "impl Hashable for S:\n",
        "    fn hash(self) -> int:\n",
        "        return self.n\n",
        "fn eq[T: Hashable](a: T, b: T) -> bool:\n",
        "    return a.equals(b)\n",
        "fn hash_of[T: Hashable](x: T) -> int:\n",
        "    return x.hash()\n",
        "fn main():\n",
        "    let a = S { n: 3 }\n",
        "    let b = S { n: 3 }\n",
        "    print(eq(a, b))\n",
        "    print(hash_of(a))\n",
    );
    assert_eq!(run_parity("hashable_super", valid), "true\n3\n");
}

#[test]
fn generic_display_helpers_print_and_stringify() {
    let source = concat!(
        "struct Tag:\n",
        "    name: string\n",
        "impl Display for Tag:\n",
        "    fn to_text(self) -> string:\n",
        "        return \"tag:\" + self.name\n",
        "fn print_twice[T: Display](x: T):\n",
        "    print(x)\n",
        "    print(to_string(x))\n",
        "fn string_of[T: Display](x: T) -> string:\n",
        "    return to_string(x)\n",
        "fn main():\n",
        "    let t = Tag { name: \"tag\" }\n",
        "    print_twice(t)\n",
        "    print(string_of(t))\n",
        "    print_twice(7)\n",
        "    print(string_of(true))\n",
    );
    assert_eq!(
        run_parity("generic_display", source),
        "tag:tag\ntag:tag\ntag:tag\n7\n7\ntrue\n"
    );
}

#[test]
fn iterator_protocol_works_concrete_and_through_a_bound() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "impl Iterator[int] for Counter:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        if self.n > 0:\n",
        "            self.n = self.n - 1\n",
        "            return Option.Some(self.n)\n",
        "        return Option.None\n",
        "fn first[T: Iterator[int]](mut it: T) -> int:\n",
        "    match it.next():\n",
        "        case Option.Some(value):\n",
        "            return value\n",
        "        case Option.None:\n",
        "            return -1\n",
        "fn main():\n",
        "    var c = Counter { n: 2 }\n",
        "    match c.next():\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match c.next():\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match c.next():\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var d = Counter { n: 2 }\n",
        "    print(first(mut d))\n",
    );
    assert_eq!(run_parity("iterator_protocol", source), "1\n0\n-1\n1\n");
}

#[test]
fn copy_and_clone_bounds_follow_compiler_derived_capabilities() {
    let source = concat!(
        "struct Pair:\n",
        "    a: int\n",
        "    b: int\n",
        "struct Holder:\n",
        "    s: string\n",
        "fn accept_copy[T: Copy](x: T) -> int:\n",
        "    return 1\n",
        "fn accept_clone[T: Clone](x: T) -> int:\n",
        "    return 2\n",
        "fn main():\n",
        "    let p = Pair { a: 1, b: 2 }\n",
        "    let h = Holder { s: \"x\" }\n",
        "    print(accept_copy(p))\n",
        "    print(accept_copy(3))\n",
        "    print(accept_clone(h))\n",
        "    print(accept_clone(\"text\"))\n",
    );
    assert_eq!(run_parity("copy_clone_bounds", source), "1\n1\n2\n2\n");
    let copy_string = checked(concat!(
        "fn accept_copy[T: Copy](x: T) -> int:\n",
        "    return 1\n",
        "fn main():\n",
        "    print(accept_copy(\"text\"))\n",
    ));
    assert!(
        copy_string
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        copy_string.diagnostics
    );
    let generic_copy = checked(concat!(
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T] Copy for Box[T]:\n",
        "    fn tag(self) -> int:\n",
        "        return 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        generic_copy
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL),
        "{:?}",
        generic_copy.diagnostics
    );
}

#[test]
fn generic_equatable_impl_works_with_bounds_and_concrete_instances() {
    let source = concat!(
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T: Equatable] Equatable for Box[T]:\n",
        "    fn equals(self, other: Box[T]) -> bool:\n",
        "        return self.value.equals(other.value)\n",
        "fn same[T: Equatable](a: T, b: T) -> bool:\n",
        "    return a.equals(b)\n",
        "fn main():\n",
        "    let a = Box { value: 3 }\n",
        "    let b = Box { value: 3 }\n",
        "    let c = Box { value: 4 }\n",
        "    print(a.equals(b))\n",
        "    print(a.equals(c))\n",
        "    print(same(a, b))\n",
        "    print(same(a, c))\n",
    );
    assert_eq!(
        run_parity("generic_equatable_impl", source),
        "true\nfalse\ntrue\nfalse\n"
    );
}

#[test]
fn primitive_display_covers_integer_widths_bool_string_and_floats() {
    let source = concat!(
        "fn main():\n",
        "    let b = true\n",
        "    print(to_string(b))\n",
        "    print(b.to_text())\n",
        "    let s = \"text\"\n",
        "    print(to_string(s))\n",
        "    print(s.to_text())\n",
        "    print(s)\n",
        "    let u: u64 = 15\n",
        "    print(u.to_text())\n",
        "    print(to_string(u))\n",
        "    let i: i8 = -3\n",
        "    print(i.to_text())\n",
        "    let f: f32 = 1.5\n",
        "    print(f.to_text())\n",
    );
    assert_eq!(
        run_parity("primitive_display_widths", source),
        "true\ntrue\ntext\ntext\ntext\n15\n15\n-3\n1.5\n"
    );
}

#[test]
fn generic_display_impl_is_used_by_print_and_to_string() {
    let source = concat!(
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T: Display] Display for Box[T]:\n",
        "    fn to_text(self) -> string:\n",
        "        return \"box\"\n",
        "fn main():\n",
        "    let b = Box { value: 7 }\n",
        "    print(b)\n",
        "    print(to_string(b))\n",
    );
    assert_eq!(run_parity("generic_display_impl", source), "box\nbox\n");
}

#[test]
fn protocol_impl_contract_clauses_are_runtime_enforced() {
    let source = concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Display for S:\n",
        "    fn to_text(self) -> string:\n",
        "        ensures result != \"\"\n",
        "        return \"s\" + to_string(self.n)\n",
        "fn main():\n",
        "    let s = S { n: 3 }\n",
        "    print(s)\n",
    );
    assert_eq!(run_parity("protocol_impl_contract", source), "s3\n");
}

#[test]
fn protocol_impl_requires_is_rejected_and_additive_ensures_is_accepted() {
    let required = checked(concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Display for S:\n",
        "    fn to_text(self) -> string:\n",
        "        requires self.n > 0\n",
        "        return \"x\"\n",
        "fn show[T: Display](x: T):\n",
        "    print(x)\n",
        "fn main():\n",
        "    show(S { n: 0 })\n",
    ));
    assert_eq!(codes(&required), ["E2029"], "{:?}", required.diagnostics);
    let additive = checked(concat!(
        "struct S:\n",
        "    n: int\n",
        "impl Display for S:\n",
        "    fn to_text(self) -> string:\n",
        "        ensures result != \"\"\n",
        "        return \"s\" + to_string(self.n)\n",
        "fn show[T: Display](x: T):\n",
        "    print(x)\n",
        "fn main():\n",
        "    show(S { n: 2 })\n",
    ));
    assert!(!additive.has_errors(), "{:?}", additive.diagnostics);
}

#[test]
fn generic_display_rejects_unrelated_to_text_traits() {
    for source in [
        concat!(
            "trait Score:\n",
            "    fn to_text(self) -> int\n",
            "struct S:\n",
            "    n: int\n",
            "impl Score for S:\n",
            "    fn to_text(self) -> int:\n",
            "        return self.n\n",
            "fn show[T: Score](x: T):\n",
            "    print(x)\n",
            "fn main():\n",
            "    show(S { n: 4 })\n",
        ),
        concat!(
            "trait Text:\n",
            "    fn to_text(self) -> string\n",
            "struct S:\n",
            "    n: int\n",
            "impl Text for S:\n",
            "    fn to_text(self) -> string:\n",
            "        return \"text\"\n",
            "fn show[T: Text](x: T) -> string:\n",
            "    return to_string(x)\n",
            "fn main():\n",
            "    show(S { n: 1 })\n",
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
            "{source:?}: {:?}",
            result.diagnostics
        );
        assert!(
            result
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code != DiagnosticCode::INTERNAL_ERROR),
            "{source:?}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn concrete_display_selection_uses_protocol_identity() {
    for (other_first, expected_order) in
        [(true, "display\ndisplay\n"), (false, "display\ndisplay\n")]
    {
        let impls = if other_first {
            concat!(
                "impl Other for S:\n",
                "    fn to_text(self) -> string:\n",
                "        return \"other\"\n",
                "impl Display for S:\n",
                "    fn to_text(self) -> string:\n",
                "        return \"display\"\n",
            )
        } else {
            concat!(
                "impl Display for S:\n",
                "    fn to_text(self) -> string:\n",
                "        return \"display\"\n",
                "impl Other for S:\n",
                "    fn to_text(self) -> string:\n",
                "        return \"other\"\n",
            )
        };
        let source = format!(
            "trait Other:\n    fn to_text(self) -> string\nstruct S:\n    n: int\n{impls}fn main():\n    let s = S {{ n: 1 }}\n    print(s)\n    print(to_string(s))\n"
        );
        assert_eq!(run_parity("display_identity", &source), expected_order);
    }
}

#[test]
fn generic_shadowed_print_and_to_string_stay_user_calls() {
    let expression = concat!(
        "fn print[T](x: T) -> int:\n",
        "    return 7\n",
        "fn to_string[T](x: T) -> string:\n",
        "    return \"user\"\n",
        "fn use[T](x: T) -> int:\n",
        "    let y = print(x)\n",
        "    return y\n",
        "fn text[T](x: T) -> string:\n",
        "    let s = to_string(x)\n",
        "    return s\n",
        "fn main():\n",
        "    assert use(1) == 7\n",
        "    assert text(true) == \"user\"\n",
    );
    assert_eq!(run_parity("shadow_generic_display", expression), "");
    let statement = concat!(
        "fn print[T](x: T):\n",
        "    return\n",
        "fn touch[T](x: T):\n",
        "    print(x)\n",
        "fn main():\n",
        "    touch(1)\n",
    );
    assert_eq!(run_parity("shadow_generic_print_stmt", statement), "");
}

#[test]
fn protocol_supertraits_accept_compiler_conformance() {
    let source = concat!(
        "trait Show extends Equatable:\n",
        "    fn label(self) -> string\n",
        "impl Show for int:\n",
        "    fn label(self) -> string:\n",
        "        return \"i\"\n",
        "trait Shown extends Display:\n",
        "    fn label(self) -> string\n",
        "impl Shown for string:\n",
        "    fn label(self) -> string:\n",
        "        return \"s\"\n",
        "trait Marker extends Copy:\n",
        "    fn mark(self) -> int\n",
        "struct P:\n",
        "    n: int\n",
        "impl Marker for P:\n",
        "    fn mark(self) -> int:\n",
        "        return self.n\n",
        "trait Repeater extends Clone:\n",
        "    fn mark(self) -> int\n",
        "struct Q:\n",
        "    s: string\n",
        "impl Repeater for Q:\n",
        "    fn mark(self) -> int:\n",
        "        return 3\n",
        "fn main():\n",
        "    assert 1.label() == \"i\"\n",
        "    assert \"x\".label() == \"s\"\n",
        "    assert P { n: 2 }.mark() == 2\n",
        "    assert Q { s: \"q\" }.mark() == 3\n",
    );
    assert_eq!(run_parity("protocol_supertrait_conformance", source), "");
    let missing = checked(concat!(
        "trait Marker extends Copy:\n",
        "    fn mark(self) -> int\n",
        "struct Q:\n",
        "    s: string\n",
        "impl Marker for Q:\n",
        "    fn mark(self) -> int:\n",
        "        return 1\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(codes(&missing), ["E2029"], "{:?}", missing.diagnostics);
}

#[test]
fn protocol_generic_bounds_deduplicate_by_arguments() {
    let preamble = concat!(
        "struct C:\n",
        "    n: int\n",
        "impl Iterator[int] for C:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        return Option.None\n",
    );
    for bounds in [
        "Iterator[int] + Iterator[string]",
        "Iterator[string] + Iterator[int]",
    ] {
        let source = format!(
            "{preamble}fn both[T: {bounds}](x: T) -> int:\n    return 0\nfn main():\n    print(both(C {{ n: 0 }}))\n"
        );
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
            "{source:?}: {:?}",
            result.diagnostics
        );
    }
    let duplicate = checked(&format!(
        "{preamble}fn both[T: Iterator[int] + Iterator[int]](x: T) -> int:\n    return 0\nfn main():\n    print(both(C {{ n: 0 }}))\n"
    ));
    assert!(!duplicate.has_errors(), "{:?}", duplicate.diagnostics);
}

#[test]
fn clone_bound_uses_existing_cloneability_rules() {
    let sealed = checked(concat!(
        "fn accept_clone[T: Clone](x: T) -> int:\n",
        "    return 1\n",
        "fn args_ok(x: Arguments) -> int:\n",
        "    return accept_clone(x)\n",
        "fn out_ok(x: ProcessOutput) -> int:\n",
        "    return accept_clone(x)\n",
        "fn json_ok(x: JsonValue) -> int:\n",
        "    return accept_clone(x)\n",
        "fn child_bad(x: Child) -> int:\n",
        "    return accept_clone(x)\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(codes(&sealed), ["E2030"], "{:?}", sealed.diagnostics);
    let resource = checked(concat!(
        "fn accept_clone[T: Clone](x: T) -> int:\n",
        "    return 1\n",
        "resource R:\n",
        "    n: int\n",
        "    fn close(mut self):\n",
        "        print(0)\n",
        "fn bad(x: R) -> int:\n",
        "    return accept_clone(x)\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(codes(&resource), ["E2030"], "{:?}", resource.diagnostics);
}

#[test]
fn protocol_bounds_reject_excluded_primitives() {
    for source in [
        "fn eq[T: Equatable](a: T, b: T) -> bool:\n    return a.equals(b)\nfn main():\n    print(eq(1.5, 1.5))\n",
        "fn h[T: Hashable](x: T) -> int:\n    return x.hash()\nfn main():\n    print(h(1.5))\n",
        "fn o[T: Ordered](a: T, b: T) -> bool:\n    return a.less_than(b)\nfn main():\n    print(o(true, false))\n",
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
            "{source:?}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn manual_copy_and_clone_implementations_are_rejected() {
    for trait_name in ["Copy", "Clone"] {
        let source = format!(
            "struct S:\n    n: int\nimpl {trait_name} for S:\n    fn mark(self) -> int:\n        return self.n\nfn main():\n    print(0)\n"
        );
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL),
            "{source:?}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn string_ordering_direct_parity() {
    let source = concat!(
        "fn compare(a: string, b: string):\n",
        "    print(a < b)\n",
        "    print(a <= b)\n",
        "    print(a > b)\n",
        "    print(a >= b)\n",
        "fn left() -> string:\n",
        "    print(1)\n",
        "    return \"a\"\n",
        "fn right() -> string:\n",
        "    print(2)\n",
        "    return \"b\"\n",
        "fn main():\n",
        "    compare(\"\", \"\")\n",
        "    compare(\"\", \"a\")\n",
        "    let first = \"apple\"\n",
        "    let second = \"banana\"\n",
        "    print(first < second)\n",
        "    print(first <= second)\n",
        "    print(first > second)\n",
        "    print(first >= second)\n",
        "    compare(second, first)\n",
        "    compare(\"a\", \"a\\0\")\n",
        "    compare(\"a\\0b\", \"a\\0c\")\n",
        "    compare(\"a\\0c\", \"a\\0b\")\n",
        "    compare(\"a\\0b\", \"a\\0b\")\n",
        "    compare(\"z\", \"é\")\n",
        "    compare(\"é\", \"e\u{0301}\")\n",
        "    print(left() < right())\n",
    );
    let less = "true\ntrue\nfalse\nfalse\n";
    let equal = "false\ntrue\nfalse\ntrue\n";
    let greater = "false\nfalse\ntrue\ntrue\n";
    let expected = [
        equal,   // both empty
        less,    // empty prefix
        less,    // apple before banana
        greater, // reversed
        less,    // trailing zero
        less,    // difference after zero
        greater, // reversed
        equal,   // identical embedded zero
        less,    // ASCII before non-ASCII
        greater, // composed vs decomposed
        "1\n2\ntrue\n",
    ]
    .concat();
    assert_eq!(run_parity("string_ordering_direct", source), expected);
}

#[test]
fn counted_string_ordering_matches_interpreter() {
    let source = concat!(
        "fn ordered[T: Ordered](a: T, b: T) -> bool:\n",
        "    return a.less_than(b)\n",
        "fn main():\n",
        "    print(ordered(\"apple\", \"banana\"))\n",
        "    print(ordered(\"banana\", \"apple\"))\n",
        "    print(ordered(\"same\", \"same\"))\n",
        "    print(ordered(\"\", \"a\"))\n",
        "    print(ordered(\"a\", \"\"))\n",
        "    print(ordered(\"a\", \"a\\0\"))\n",
        "    print(ordered(\"a\\0b\", \"a\\0c\"))\n",
        "    print(ordered(\"a\\0c\", \"a\\0b\"))\n",
        "    print(ordered(\"z\", \"é\"))\n",
        "    print(ordered(\"é\", \"z\"))\n",
        "    print(\"a\\0b\".less_than(\"a\\0c\"))\n",
        "    print(\"a\\0b\" == \"a\\0c\")\n",
        "    print(\"a\\0b\" != \"a\\0c\")\n",
        "    print(\"a\\0b\" == \"a\\0b\")\n",
    );
    assert_eq!(
        run_parity("counted_string_ordering", source),
        "true\nfalse\nfalse\ntrue\nfalse\ntrue\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\ntrue\n"
    );
}
