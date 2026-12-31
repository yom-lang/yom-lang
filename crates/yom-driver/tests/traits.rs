//! Trait declaration checking (ADR-032, P4.04).

use std::fs;
use std::process::Command;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_driver::build_file;
use yom_hir::monomorphize;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::TypeCheckResult;
use yom_types::check_module;

fn checked(source: &str) -> TypeCheckResult {
    let file = SourceFile::new(SourceId::from_index(0), "trait.yom", source);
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
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "resolve diagnostics: {:?}",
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

fn all_diagnostics(source: &str) -> Vec<Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "trait.yom", source);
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
    let resolved = resolve_module(&parsed.module);
    let mut diagnostics = resolved.diagnostics.clone();
    diagnostics.extend(check_module(&parsed.module, &resolved.resolution).diagnostics);
    diagnostics
}

fn check_pipeline(label: &str, source: &str) -> yom_driver::CheckOutcome {
    let dir = std::env::temp_dir().join(format!("yom-trait-check-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    fs::write(&path, source).unwrap();
    let outcome = yom_driver::check_file(&path);
    let _ = fs::remove_dir_all(dir);
    outcome
}

fn run_parity(label: &str, source: &str) -> String {
    let file = SourceFile::new(SourceId::from_index(0), "trait.yom", source);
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
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "resolve diagnostics: {:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let mut module =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    monomorphize(&mut module).unwrap();
    let mir = yom_mir::lower_module(&module).unwrap();
    let errors = yom_ownership::validate_module(&mir);
    assert!(errors.is_empty(), "{errors:?}");
    let verified = yom_mir::verify_module(&mir).unwrap();
    let interpreted = Interpreter::new().run_main(&verified);
    assert!(matches!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 }
    ));

    let dir = std::env::temp_dir().join(format!("yom-traits-{label}-{}", std::process::id()));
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
    fs::remove_dir_all(dir).unwrap();
    interpreted.stdout
}

#[test]
fn trait_declarations_accept_generic_signatures_and_supertraits() {
    let result = checked(concat!(
        "pub trait Shape:\n",
        "    fn area(self) -> float\n",
        "    fn rename(mut self, name: string) -> string\n",
        "        requires name != \"\"\n",
        "        ensures result != \"\"\n",
        "trait Named:\n",
        "    fn name(self) -> string\n",
        "trait Fingerprint extends Named:\n",
        "    fn fingerprint(self) -> int\n",
        "trait Stream[T]:\n",
        "    fn next(mut self) -> Option[T]\n",
        "trait Combine[T] extends Named + Equatable:\n",
        "    fn merge(self, other: Self) -> Self\n",
        "    fn reset(mut self) -> Result[void, string]\n",
        "fn main():\n",
        "    print(1)\n",
    ));
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
}

#[test]
fn trait_declarations_validate_names_receivers_and_methods() {
    for (source, code) in [
        (
            "trait Display:\n    fn show(self) -> string\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "struct Ordered:\n    value: int\n",
            DiagnosticCode::BUILTIN_TYPE_REDEFINED,
        ),
        (
            "trait Shape:\n    fn area() -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Shape:\n    fn area(self) -> float\n    fn area(self) -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Shape:\n    fn area(self, missing: Missing) -> float\n",
            DiagnosticCode::UNKNOWN_TYPE,
        ),
        (
            "trait Shape extends Missing:\n    fn area(self) -> float\n",
            DiagnosticCode::INVALID_TRAIT,
        ),
        (
            "trait Base[T]:\n    fn value(self) -> T\ntrait Bad extends Base:\n    fn other(self) -> int\n",
            DiagnosticCode::INVALID_GENERIC,
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn trait_supertraits_detect_cycles_and_conflicting_signatures() {
    let cycle = checked(concat!(
        "trait A extends B:\n    fn a(self) -> int\n",
        "trait B extends A:\n    fn b(self) -> int\n",
    ));
    assert_eq!(codes(&cycle), ["E2028"]);
    assert!(cycle.diagnostics[0].message.contains("supertrait cycle"));

    let generic_cycle = checked(concat!(
        "trait Loop[T] extends Loop[Option[T]]:\n    fn value(self) -> T\n",
        "fn read[T: Loop[int]](x: T) -> int:\n    return x.value()\n",
    ));
    assert_eq!(codes(&generic_cycle), ["E2028"]);
    assert!(
        generic_cycle.diagnostics[0]
            .message
            .contains("supertrait cycle")
    );

    let conflict = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Text:\n    fn value(self) -> string\n",
        "trait Bad extends Base[int] + Text:\n    fn other(self) -> int\n",
    ));
    assert_eq!(codes(&conflict), ["E2028"]);
    assert!(
        conflict.diagnostics[0]
            .message
            .contains("conflicting signatures")
    );
    assert!(conflict.diagnostics[0].message.contains("value"));

    let repeated_conflict = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Bad extends Base[int] + Base[string]:\n    fn other(self) -> int\n",
    ));
    assert_eq!(codes(&repeated_conflict), ["E2028"]);
    assert!(
        repeated_conflict.diagnostics[0]
            .message
            .contains("conflicting signatures")
    );

    let child_conflict = checked(concat!(
        "trait Base:\n    fn value(self) -> int\n",
        "trait Bad extends Base:\n    fn value(self) -> string\n",
    ));
    assert_eq!(codes(&child_conflict), ["E2028"]);
    assert!(
        child_conflict.diagnostics[0]
            .message
            .contains("conflicts with the inherited signature")
    );

    let compatible = checked(concat!(
        "trait Base[T]:\n    fn value(self) -> T\n",
        "trait Text:\n    fn value(self) -> string\n",
        "trait Good extends Base[string] + Text:\n    fn other(self) -> int\n",
        "trait Repeat extends Base[string] + Base[string]:\n    fn other(self) -> int\n",
        "trait Same extends Base[string]:\n    fn value(self) -> string\n",
    ));
    assert!(!compatible.has_errors(), "{:?}", compatible.diagnostics);
}

#[test]
fn trait_implementations_dispatch_concrete_methods() {
    let source = concat!(
        "trait Shape:\n",
        "    fn area(self) -> int\n",
        "    fn bump(mut self, delta: int) -> int\n",
        "trait Named:\n",
        "    fn label(self) -> int\n",
        "trait Same:\n",
        "    fn same(self, other: Self) -> bool\n",
        "trait Convert[T]:\n",
        "    fn convert(self) -> T\n",
        "struct Circle:\n",
        "    radius: int\n",
        "struct Counter:\n",
        "    n: int\n",
        "impl Shape for Circle:\n",
        "    fn area(self) -> int:\n",
        "        return self.radius * self.radius\n",
        "    fn bump(mut self, delta: int) -> int:\n",
        "        self.radius = self.radius + delta\n",
        "        return self.radius\n",
        "impl Named for Circle:\n",
        "    fn label(self) -> int:\n",
        "        return self.radius + 1\n",
        "impl Same for Circle:\n",
        "    fn same(self, other: Self) -> bool:\n",
        "        return self.radius == other.radius\n",
        "impl Convert[int] for Counter:\n",
        "    fn convert(self) -> int:\n",
        "        return self.n\n",
        "fn main():\n",
        "    var c = Circle { radius: 3 }\n",
        "    let other = Circle { radius: 4 }\n",
        "    print(c.area())\n",
        "    print(c.bump(2))\n",
        "    print(c.label())\n",
        "    print(c.same(other))\n",
        "    print(c.same(Circle { radius: 5 }))\n",
        "    let counter = Counter { n: 7 }\n",
        "    print(counter.convert())\n",
    );
    assert_eq!(run_parity("dispatch", source), "9\n5\n6\nfalse\ntrue\n7\n");
}

#[test]
fn trait_implementations_reject_mismatched_or_conflicting_methods() {
    for (source, code) in [
        (
            "trait Shape:\n    fn area(self) -> int\n    fn bump(mut self) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 1\n    fn extra(self) -> int:\n        return 2\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(mut self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self, delta: int) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self, take delta: int) -> int:\n        return delta\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self) -> string:\n        return \"x\"\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 1\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 2\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\n    fn area(self) -> int:\n        return 1\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 2\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Circle:\n    radius: int\nimpl Missing for Circle:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            "trait Shape[T]:\n    fn area(self) -> T\nstruct Circle:\n    radius: int\nimpl Shape for Circle:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_GENERIC,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nstruct Box[T]:\n    value: T\nimpl[T, U] Shape for Box[T]:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_GENERIC,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nresource R:\n    n: int\n    fn close(mut self):\n        print(self.n)\nimpl Shape for R:\n    fn area(self) -> int:\n        return self.n\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn trait_implementations_report_ambiguous_method_calls() {
    let result = checked(concat!(
        "trait A:\n    fn value(self) -> int\n",
        "trait B:\n    fn value(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl A for S:\n    fn value(self) -> int:\n        return 1\n",
        "impl B for S:\n    fn value(self) -> int:\n        return 2\n",
        "fn main():\n    let s = S { n: 0 }\n    print(s.value())\n",
    ));
    assert_eq!(codes(&result), ["E2031"]);
}

#[test]
fn trait_signatures_substitute_self_and_parameters_in_generic_types() {
    let source = concat!(
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "trait Maker:\n    fn make(self) -> Pair[Self, int]\n",
        "trait Get[T]:\n    fn get(self) -> Pair[T, int]\n",
        "trait Arg[T]:\n    fn arg(self) -> T\n",
        "struct S:\n    n: int\n",
        "impl Maker for S:\n    fn make(self) -> Pair[Self, int]:\n",
        "        return Pair { left: self, right: self.n }\n",
        "impl Get[int] for S:\n    fn get(self) -> Pair[int, int]:\n",
        "        return Pair { left: self.n, right: self.n }\n",
        "impl Arg[Self] for S:\n    fn arg(self) -> Self:\n        return self\n",
        "fn main():\n    let s = S { n: 7 }\n",
        "    let p = s.make()\n    print(p.left.n)\n    print(p.right)\n",
        "    let q = s.get()\n    print(q.left)\n",
        "    let r = s.arg()\n    print(r.n)\n",
    );
    assert_eq!(run_parity("generic_self_types", source), "7\n7\n7\n7\n");
    let bad = checked(concat!(
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "trait Get[T]:\n    fn get(self) -> Pair[T, int]\n",
        "struct S:\n    n: int\n",
        "impl Get[bool] for S:\n    fn get(self) -> Pair[S, int]:\n",
        "        return Pair { left: self, right: self.n }\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        bad.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL),
        "{:?}",
        bad.diagnostics
    );
}

#[test]
fn trait_signatures_respect_user_option_and_result_shadowing() {
    let source = concat!(
        "enum Option[T]:\n    None\n    Some(T)\n",
        "enum Result[T, E]:\n    Ok(T)\n    Err(E)\n",
        "trait Wrap:\n    fn wrap(self) -> Option[int]\n",
        "    fn result(self) -> Result[int, string]\n",
        "struct S:\n    n: int\n",
        "impl Wrap for S:\n    fn wrap(self) -> Option[int]:\n",
        "        return Option.Some(self.n)\n",
        "    fn result(self) -> Result[int, string]:\n",
        "        return Result.Ok(self.n)\n",
        "fn main():\n    let s = S { n: 4 }\n",
        "    match s.wrap():\n        case Option.Some(v):\n            print(v)\n",
        "        case Option.None:\n            print(0)\n",
        "    match s.result():\n        case Result.Ok(v):\n            print(v)\n",
        "        case Result.Err(e):\n            print(e)\n",
    );
    assert_eq!(run_parity("trait_user_option", source), "4\n4\n");
    let bad = checked(concat!(
        "struct Option:\n    n: int\n",
        "trait Wrap:\n    fn wrap(self) -> Option[int]\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        bad.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UNKNOWN_TYPE
                && diagnostic.message.contains("declared as a user type")
        }),
        "{:?}",
        bad.diagnostics
    );
}

#[test]
fn trait_declarations_validate_storage_types_without_impls() {
    for (source, code) in [
        (
            "trait Weird:\n    fn take(self, values: [Option[int]; 2])\nfn main():\n    print(0)\n",
            DiagnosticCode::UNKNOWN_TYPE,
        ),
        (
            "trait Weird:\n    fn take(self, values: [int; 1048577])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "resource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\ntrait Weird:\n    fn take(self, value: Option[Ticket])\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_RESOURCE,
        ),
        (
            "resource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\ntrait Weird:\n    fn take(self, value: Result[Ticket, int])\nfn main():\n    print(0)\n",
            DiagnosticCode::INVALID_RESOURCE,
        ),
        (
            "enum Choice[T]:\n    Empty\n    Value(T)\ntrait Weird:\n    fn take(self, values: [Choice[int]; 2])\nfn main():\n    print(0)\n",
            DiagnosticCode::UNKNOWN_TYPE,
        ),
        (
            "struct Pair[A, B]:\n    left: A\n    right: B\ntrait Weird:\n    fn take(self, values: [Pair[int, int]; 1048577])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "struct Big[T]:\n    value: T\ntrait Weird:\n    fn take(self, values: [Big[[int; 1048576]]; 9])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "struct Big:\n    a: int\n    b: int\n    c: int\n    d: int\n    e: int\n    f: int\n    g: int\n    h: int\n    i: int\ntrait Weird:\n    fn take(self, values: [Big; 1048576])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "struct Big9[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\n    f: T\n    g: T\n    h: T\n    i: T\ntrait Weird:\n    fn take(self, value: Big9[[int; 1048576]])\nfn main():\n    print(0)\n",
            DiagnosticCode::STRUCT_ERROR,
        ),
        (
            "struct Big9[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\n    f: T\n    g: T\n    h: T\n    i: T\ntrait Weird:\n    fn take(self, values: [Big9[Option[int]]; 1048576])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "struct Big5[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\ntrait Weird:\n    fn take(self, values: [Big5[JsonError]; 1048576])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
        (
            "struct Big5[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\ntrait Weird:\n    fn take(self, values: [Big5[Termination]; 1048576])\nfn main():\n    print(0)\n",
            DiagnosticCode::LITERAL_OUT_OF_RANGE,
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
    let resource_array = checked(concat!(
        "resource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\n",
        "trait Weird:\n    fn take(self, values: [Result[Ticket, int]; 2])\n",
        "fn main():\n    print(0)\n",
    ));
    assert_eq!(
        resource_array.diagnostics.len(),
        1,
        "{:?}",
        resource_array.diagnostics
    );
    assert_eq!(
        resource_array.diagnostics[0].code,
        DiagnosticCode::INVALID_RESOURCE
    );
    let valid_unit_enums = checked(concat!(
        "struct Big9[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\n    f: T\n    g: T\n    h: T\n    i: T\n",
        "trait Weird:\n",
        "    fn first(self, values: [Big9[InputError]; 1048576])\n",
        "    fn second(self, values: [Big9[FileError]; 1048576])\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        !valid_unit_enums.has_errors(),
        "{:?}",
        valid_unit_enums.diagnostics
    );
}

#[test]
fn trait_declarations_keep_user_type_names_in_diagnostics() {
    let result = checked(concat!(
        "resource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\n",
        "trait Keeps:\n    fn take(self, value: Option[Ticket])\n",
        "fn main():\n    print(0)\n",
    ));
    let message = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_RESOURCE)
        .expect("resource diagnostic")
        .message
        .clone();
    assert!(message.contains("Ticket"), "{message}");
    assert!(
        !message.contains("struct#sym") && !message.contains("enum#sym"),
        "{message}"
    );

    let result = checked(concat!(
        "struct Point:\n    x: int\n",
        "trait Holder:\n    fn get(self) -> Option[Point]\n    fn result(self) -> Result[void, Point]\n",
        "fn main():\n    let p = Point { x: 1 }\n    let opt = Option.Some(p)\n",
        "    let n: int = opt\n",
        "    let r: Result[void, Point] = Result.Ok\n    let m: int = r\n",
    ));
    let messages = result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect::<Vec<_>>();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("Option[Point]")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("Result[void, Point]")),
        "{messages:?}"
    );
    assert!(
        messages.iter().all(|message| !message.contains("#sym")),
        "{messages:?}"
    );
}

#[test]
fn self_is_reserved_in_type_declarations_and_type_parameters() {
    for source in [
        "struct Self:\n    n: int\n",
        "enum Self:\n    A\n",
        "resource Self:\n    n: int\n    fn close(mut self):\n        print(self.n)\n",
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::BUILTIN_TYPE_REDEFINED),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
    let diagnostics = all_diagnostics("trait X[Self]:\n    fn value(self) -> int\n");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::BUILTIN_TYPE_REDEFINED),
        "{diagnostics:?}"
    );
}

#[test]
fn generic_bound_proofs_check_unused_and_forwarded_templates() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Circle:\n    radius: int\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius\n",
        "fn needs_shape[T: Shape](x: T) -> int:\n    return 1\n",
        "fn forward[T: Shape](x: T) -> int:\n    return needs_shape(x)\n",
        "fn explicit[T: Shape](x: T) -> int:\n    return needs_shape[T](x)\n",
        "fn main():\n    let c = Circle { radius: 2 }\n",
        "    print(forward(c))\n    print(explicit(c))\n",
    );
    assert_eq!(run_parity("forward_bounds", source), "1\n1\n");

    let dependent = concat!(
        "trait Convert[T]:\n    fn convert(self) -> T\n",
        "struct S:\n    n: int\n",
        "impl Convert[int] for S:\n    fn convert(self) -> int:\n        return self.n\n",
        "fn needs[A, B: Convert[A]](a: A, b: B) -> int:\n    return 1\n",
        "fn forward[A, B: Convert[A]](a: A, b: B) -> int:\n    return needs(a, b)\n",
        "fn main():\n    let s = S { n: 1 }\n    print(forward(1, s))\n",
    );
    assert_eq!(run_parity("dependent_bounds", dependent), "1\n");

    let preamble = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "fn needs_shape[T: Shape](x: T) -> int:\n    return 1\n",
    );
    for (source, code) in [
        (
            format!(
                "{preamble}fn unused[U](x: U, n: int) -> int:\n    return needs_shape(n)\nfn main():\n    print(0)\n"
            ),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            format!(
                "{preamble}fn outer[U](x: U) -> int:\n    return needs_shape(x)\nfn main():\n    print(0)\n"
            ),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            "trait Shape:\n    fn area(self) -> int\nfn needs_eq[T: Equatable](x: T) -> int:\n    return 1\nfn unused[U](x: U) -> int:\n    return needs_eq(x)\nfn main():\n    print(0)\n"
                .to_owned(),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
    ] {
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn self_in_trait_bounds_and_supertraits_resolves_to_the_receiver_type() {
    let valid = concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived[T: Base[Self]]:\n    fn child(self) -> T\n",
        "struct S:\n    n: int\n",
        "impl Base[S] for S:\n    fn base(self) -> S:\n        return self\n",
        "impl Derived[S] for S:\n    fn child(self) -> S:\n        return self\n",
        "fn main():\n    let s = S { n: 1 }\n    let r = s.child()\n    print(r.n)\n",
    );
    assert_eq!(run_parity("self_bound", valid), "1\n");

    let invalid = checked(concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived[T: Base[Self]]:\n    fn child(self) -> T\n",
        "struct S:\n    n: int\n",
        "struct Other:\n    n: int\n",
        "impl Base[Other] for S:\n    fn base(self) -> Other:\n        return Other { n: self.n }\n",
        "impl Derived[S] for S:\n    fn child(self) -> S:\n        return self\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        invalid.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED
                && diagnostic.message.contains("Base[S]")
        }),
        "{:?}",
        invalid.diagnostics
    );

    let forwarding = concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "struct S:\n    n: int\n",
        "impl Base[S] for S:\n    fn base(self) -> S:\n        return self\n",
        "impl Base[Option[S]] for S:\n    fn base(self) -> Option[S]:\n        return Option.Some(self)\n",
        "impl Base[Pair[S, int]] for S:\n    fn base(self) -> Pair[S, int]:\n",
        "        return Pair { left: self, right: self.n }\n",
        "trait DerivedOption extends Base[Option[Self]]:\n    fn child_option(self) -> int\n",
        "trait DerivedPair extends Base[Pair[Self, int]]:\n    fn child_pair(self) -> int\n",
        "impl DerivedOption for S:\n    fn child_option(self) -> int:\n        return self.n\n",
        "impl DerivedPair for S:\n    fn child_pair(self) -> int:\n        return self.n\n",
        "fn needs_option[U: Base[Option[U]]](x: U) -> int:\n    return 7\n",
        "fn needs_pair[U: Base[Pair[U, int]]](x: U) -> int:\n    return 8\n",
        "fn forward_option[T: DerivedOption](x: T) -> int:\n    return needs_option(x)\n",
        "fn forward_pair[T: DerivedPair](x: T) -> int:\n    return needs_pair(x)\n",
        "fn main():\n    let s = S { n: 1 }\n",
        "    print(forward_option(s))\n    print(forward_pair(s))\n",
    );
    assert_eq!(run_parity("self_supertraits", forwarding), "7\n8\n");
}

#[test]
fn trait_pattern_respects_user_option_and_result_shadowing() {
    let source = concat!(
        "enum Option[T]:\n    Empty\n    Value(T)\n",
        "enum Result[T, E]:\n    Ok(T)\n    Err(E)\n",
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived extends Base[Option[int]]:\n    fn derived(self) -> int\n",
        "trait DerivedResult extends Base[Result[int, string]]:\n    fn derived_result(self) -> int\n",
        "trait DerivedSelf extends Base[Option[Self]]:\n    fn derived_self(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Base[Option[int]] for S:\n    fn base(self) -> Option[int]:\n        return Option.Empty\n",
        "impl Base[Result[int, string]] for S:\n    fn base(self) -> Result[int, string]:\n        return Result.Ok(self.n)\n",
        "impl Base[Option[S]] for S:\n    fn base(self) -> Option[S]:\n        return Option.Value(self)\n",
        "impl Derived for S:\n    fn derived(self) -> int:\n        return self.n\n",
        "impl DerivedResult for S:\n    fn derived_result(self) -> int:\n        return self.n\n",
        "impl DerivedSelf for S:\n    fn derived_self(self) -> int:\n        return self.n\n",
        "fn needs[U: Base[Option[int]]](x: U) -> int:\n    return 7\n",
        "fn needs_result[U: Base[Result[int, string]]](x: U) -> int:\n    return 8\n",
        "fn needs_self[U: Base[Option[U]]](x: U) -> int:\n    return 9\n",
        "fn forward[T: Derived](x: T) -> int:\n    return needs(x)\n",
        "fn forward_result[T: DerivedResult](x: T) -> int:\n    return needs_result(x)\n",
        "fn forward_self[T: DerivedSelf](x: T) -> int:\n    return needs_self(x)\n",
        "fn main():\n    let s = S { n: 1 }\n",
        "    print(forward(s))\n    print(forward_result(s))\n    print(forward_self(s))\n",
    );
    assert_eq!(run_parity("shadowed_trait_args", source), "7\n8\n9\n");
}

#[test]
fn trait_parameter_bounds_are_checked_at_implementations() {
    let invalid = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Convert[T: Shape]:\n    fn convert(self) -> T\n",
        "struct Plain:\n    n: int\n",
        "struct S:\n    x: int\n",
        "impl Convert[Plain] for S:\n    fn convert(self) -> Plain:\n",
        "        return Plain { n: self.x }\n",
        "fn use_bound[U: Convert[Plain]](u: U) -> int:\n    return 1\n",
        "fn main():\n    let s = S { x: 1 }\n    print(use_bound(s))\n",
    ));
    assert!(
        invalid
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        invalid.diagnostics
    );
    assert!(
        invalid
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("Plain")),
        "{:?}",
        invalid.diagnostics
    );

    let valid = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Named:\n    fn name(self) -> int\n",
        "trait Convert[T: Shape]:\n    fn convert(self) -> T\n",
        "struct Plain:\n    n: int\n",
        "struct S:\n    x: int\n",
        "impl Shape for Plain:\n    fn area(self) -> int:\n        return self.n\n",
        "impl Named for Plain:\n    fn name(self) -> int:\n        return self.n\n",
        "impl Convert[Plain] for S:\n    fn convert(self) -> Plain:\n        return Plain { n: self.x }\n",
        "fn use_bound[U: Convert[Plain]](u: U) -> int:\n    return 1\n",
        "fn main():\n    let s = S { x: 1 }\n    print(use_bound(s))\n",
    );
    assert_eq!(run_parity("trait_param_bound", valid), "1\n");

    let missing_named = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Named:\n    fn name(self) -> int\n",
        "trait Convert[T: Shape + Named]:\n    fn convert(self) -> T\n",
        "struct Plain:\n    n: int\n",
        "struct S:\n    x: int\n",
        "impl Shape for Plain:\n    fn area(self) -> int:\n        return self.n\n",
        "impl Convert[Plain] for S:\n    fn convert(self) -> Plain:\n        return Plain { n: self.x }\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        missing_named
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        missing_named.diagnostics
    );
}

#[test]
fn bound_declarations_validate_trait_names_and_arity() {
    for source in [
        "struct Box[T: Missing]:\n    value: T\n",
        "enum Choice[T: Missing]:\n    Value(T)\n",
        "trait Marker[T: Missing]:\n    fn m(self) -> T\n",
        "trait Shape:\n    fn area(self) -> int\ntrait Convert[T: Shape]:\n    fn c(self) -> T\nstruct S:\n    n: int\nimpl[T: Missing] Convert[T] for S:\n    fn c(self) -> T:\n        return self.n\n",
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_GENERIC),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
    for source in [
        "trait Convert[T]:\n    fn convert(self) -> T\nfn f[T: Convert[Self]](x: T) -> int:\n    return 0\n",
        "trait Convert[T]:\n    fn convert(self) -> T\nstruct Box[T: Convert[Self]]:\n    value: T\n",
        "trait Convert[T]:\n    fn convert(self) -> T\nenum Choice[T: Convert[Self]]:\n    Value(T)\n",
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::UNKNOWN_TYPE),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn trait_contracts_are_inherited_and_additive_ensure_checks_apply() {
    let source = concat!(
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires bonus >= 0\n",
        "        ensures result >= bonus\n",
        "        ensures result <= 100\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, delta: int) -> int:\n",
        "        requires delta >= 0\n",
        "        ensures result >= 10\n",
        "        return self.correct + delta\n",
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T: Scored] Scored for Box[T]:\n",
        "    fn score(self, bonus: int) -> int:\n",
        "        return self.value.score(bonus)\n",
        "fn evaluate[T: Scored](item: T, bonus: int) -> int:\n",
        "    return item.score(bonus)\n",
        "fn main():\n",
        "    let exam = Exam { correct: 7 }\n",
        "    print(exam.score(3))\n",
        "    print(evaluate(exam, 4))\n",
        "    let boxed = Box { value: exam }\n",
        "    print(boxed.score(5))\n",
        "    print(evaluate(boxed, 6))\n",
    );
    assert_eq!(run_parity("trait_contracts", source), "10\n11\n12\n13\n");
}

#[test]
fn trait_contracts_type_check_and_reject_strengthened_preconditions() {
    let non_bool = checked(concat!(
        "trait Scored:\n",
        "    fn score(self) -> int\n",
        "        ensures result\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&non_bool).contains(&"E2012".to_owned()),
        "{:?}",
        non_bool.diagnostics
    );
    let impure = checked(concat!(
        "trait Noisy:\n",
        "    fn run(self, n: int) -> int\n",
        "        ensures print(n) == n\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&impure).contains(&"E2013".to_owned()),
        "{:?}",
        impure.diagnostics
    );
    let generic_result = checked(concat!(
        "trait Boxed[T]:\n",
        "    fn get(self) -> T\n",
        "        ensures result == result\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&generic_result).contains(&"E2032".to_owned()),
        "{:?}",
        generic_result.diagnostics
    );
    for source in [
        concat!(
            "trait Boxed[T]:\n",
            "    fn get(self) -> T\n",
            "        ensures Result.Ok: true\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        concat!(
            "trait Owned:\n",
            "    fn get(self) -> Self\n",
            "        ensures Result.Err: true\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        concat!(
            "trait Boxed[T]:\n",
            "    fn get(self) -> Option[T]\n",
            "        ensures Result.Ok: true\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        concat!(
            "enum Choice[T]:\n",
            "    Value(T)\n",
            "trait Boxed[T]:\n",
            "    fn get(self) -> Choice[T]\n",
            "        ensures Result.Ok: true\n",
            "fn main():\n",
            "    print(0)\n",
        ),
        concat!(
            "enum Result[T]:\n",
            "    Value(T)\n",
            "trait Boxed[T]:\n",
            "    fn get(self) -> Result[T]\n",
            "        ensures Result.Ok: true\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    ] {
        let result = checked(source);
        assert!(
            codes(&result).contains(&"E2027".to_owned()),
            "{source:?}: {:?}",
            result.diagnostics
        );
    }
    let unknown_signature = checked(concat!(
        "trait Bad:\n",
        "    fn f(self, x: UnknownType) -> int\n",
        "        requires true\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(
        codes(&unknown_signature),
        ["E2006"],
        "{:?}",
        unknown_signature.diagnostics
    );
    let self_dependent = checked(concat!(
        "trait Positive:\n",
        "    fn check(self) -> int\n",
        "        requires self > 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&self_dependent).contains(&"E2032".to_owned()),
        "{:?}",
        self_dependent.diagnostics
    );
    let self_field = checked(concat!(
        "trait Positive:\n",
        "    fn check(self) -> int\n",
        "        requires self.value > 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&self_field).contains(&"E2032".to_owned()),
        "{:?}",
        self_field.diagnostics
    );
    let strengthened = checked(concat!(
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires bonus >= 0\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, delta: int) -> int:\n",
        "        requires delta >= -1\n",
        "        return self.correct + delta\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(
        codes(&strengthened),
        ["E2029"],
        "{:?}",
        strengthened.diagnostics
    );
    assert!(
        strengthened.diagnostics[0]
            .message
            .contains("cannot strengthen inherited preconditions")
    );
    let added = checked(concat!(
        "trait Scored:\n",
        "    fn score(self) -> int\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self) -> int:\n",
        "        requires self.correct > 0\n",
        "        return self.correct\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(codes(&added), ["E2029"], "{:?}", added.diagnostics);
    let operand_order = checked(concat!(
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires bonus + 1 > 0\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, delta: int) -> int:\n",
        "        requires 1 + delta > 0\n",
        "        return self.correct\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert_eq!(
        codes(&operand_order),
        ["E2029"],
        "{:?}",
        operand_order.diagnostics
    );
}

#[test]
fn trait_contracts_allow_checked_helpers_matching_clauses_and_selectors() {
    let source = concat!(
        "fn nonnegative(n: int) -> bool:\n",
        "    return n >= 0\n",
        "trait Scored:\n",
        "    fn score(self, bonus: int) -> int\n",
        "        requires nonnegative(bonus)\n",
        "        ensures result >= bonus\n",
        "    fn check(self, n: int) -> Result[int, string]\n",
        "        ensures Result.Ok: n > 0\n",
        "struct Exam:\n",
        "    correct: int\n",
        "impl Scored for Exam:\n",
        "    fn score(self, delta: int) -> int:\n",
        "        requires nonnegative(delta)\n",
        "        ensures result >= delta\n",
        "        return self.correct + delta\n",
        "    fn check(self, n: int) -> Result[int, string]:\n",
        "        ensures Result.Ok: n > 0\n",
        "        return Result.Ok(n)\n",
        "fn main():\n",
        "    let exam = Exam { correct: 7 }\n",
        "    print(exam.score(3))\n",
        "    match exam.check(2):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(message):\n",
        "            print(0)\n",
    );
    assert_eq!(run_parity("trait_contract_selectors", source), "10\n2\n");
}

#[test]
fn trait_contracts_allow_fixed_fields_of_concrete_struct_results() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int\n",
        "trait Origin:\n",
        "    fn make(self, seed: int) -> Point\n",
        "        ensures result.x >= seed\n",
        "struct Builder:\n",
        "    base: int\n",
        "impl Origin for Builder:\n",
        "    fn make(self, seed: int) -> Point:\n",
        "        return Point { x: self.base + seed, y: 0 }\n",
        "fn main():\n",
        "    let builder = Builder { base: 4 }\n",
        "    print(builder.make(3).x)\n",
    );
    assert_eq!(run_parity("trait_contract_result_field", source), "7\n");
}

#[test]
fn trait_contracts_allow_fixed_fields_of_concrete_generic_instances() {
    let source = concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Band:\n",
        "    fn clamp(self, b: Box[int]) -> int\n",
        "        requires b.tag >= 0\n",
        "        ensures result >= b.tag\n",
        "    fn make(self, seed: int) -> Box[int]\n",
        "        ensures result.tag >= seed\n",
        "struct Reader:\n",
        "    base: int\n",
        "    kept: int\n",
        "impl Band for Reader:\n",
        "    fn clamp(self, b: Box[int]) -> int:\n",
        "        return b.tag + self.base\n",
        "    fn make(self, seed: int) -> Box[int]:\n",
        "        return Box { tag: seed + self.base, value: self.kept }\n",
        "fn main():\n",
        "    let reader = Reader { base: 1, kept: 9 }\n",
        "    let boxed = Box { tag: 2, value: 7 }\n",
        "    print(reader.clamp(boxed))\n",
        "    print(reader.make(4).tag)\n",
    );
    assert_eq!(
        run_parity("trait_contract_generic_instance_field", source),
        "3\n5\n"
    );
}

#[test]
fn trait_contracts_allow_fixed_fields_of_generic_struct_templates() {
    let source = concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Tagged[T]:\n",
        "    fn tag_of(self, b: Box[T]) -> int\n",
        "        requires b.tag >= 0\n",
        "        ensures result >= b.tag\n",
        "    fn pack(self, seed: int, take value: T) -> Box[T]\n",
        "        ensures result.tag >= seed\n",
        "struct Holder[U]:\n",
        "    base: int\n",
        "impl[U] Tagged[U] for Holder[U]:\n",
        "    fn tag_of(self, b: Box[U]) -> int:\n",
        "        return b.tag\n",
        "    fn pack(self, seed: int, take value: U) -> Box[U]:\n",
        "        return Box { tag: seed, value: value }\n",
        "fn main():\n",
        "    let holder: Holder[int] = Holder { base: 1 }\n",
        "    let boxed = Box { tag: 2, value: 7 }\n",
        "    print(holder.tag_of(boxed))\n",
        "    let value = 9\n",
        "    let packed = holder.pack(4, move value)\n",
        "    print(packed.tag)\n",
    );
    assert_eq!(
        run_parity("trait_contract_generic_template_field", source),
        "2\n4\n"
    );
}

#[test]
fn trait_contracts_allow_generic_trait_fields_in_concrete_impls() {
    let source = concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Tagged[T]:\n",
        "    fn tag_of(self, b: Box[T]) -> int\n",
        "        requires b.tag >= 0\n",
        "        ensures result >= b.tag\n",
        "    fn pack(self, seed: int) -> Box[T]\n",
        "        requires seed >= 0\n",
        "        ensures result.tag >= seed\n",
        "struct Reader:\n",
        "    base: int\n",
        "impl Tagged[int] for Reader:\n",
        "    fn tag_of(self, b: Box[int]) -> int:\n",
        "        return b.tag\n",
        "    fn pack(self, seed: int) -> Box[int]:\n",
        "        return Box { tag: seed, value: self.base }\n",
        "fn main():\n",
        "    let reader = Reader { base: 0 }\n",
        "    let boxed = Box { tag: 3, value: 9 }\n",
        "    print(reader.tag_of(boxed))\n",
        "    print(reader.pack(5).tag)\n",
    );
    assert_eq!(
        run_parity("trait_contract_generic_trait_concrete_impl", source),
        "3\n5\n"
    );
}

#[test]
fn trait_contracts_allow_nested_generic_struct_fixed_fields() {
    let source = concat!(
        "struct Inner[T]:\n",
        "    value: T\n",
        "struct Outer[T]:\n",
        "    tag: int\n",
        "    item: T\n",
        "trait Nested[T]:\n",
        "    fn read(self, o: Outer[Inner[T]]) -> int\n",
        "        requires o.tag >= 0\n",
        "        ensures result >= o.tag\n",
        "    fn pass(self, take o: Outer[Inner[T]]) -> Outer[Inner[T]]\n",
        "        requires o.tag >= 0\n",
        "        ensures result.tag >= 0\n",
        "struct Reader:\n",
        "    base: int\n",
        "impl Nested[int] for Reader:\n",
        "    fn read(self, o: Outer[Inner[int]]) -> int:\n",
        "        return o.tag\n",
        "    fn pass(self, take o: Outer[Inner[int]]) -> Outer[Inner[int]]:\n",
        "        return o\n",
        "struct Holder[U]:\n",
        "    base: int\n",
        "impl[U] Nested[U] for Holder[U]:\n",
        "    fn read(self, o: Outer[Inner[U]]) -> int:\n",
        "        return o.tag\n",
        "    fn pass(self, take o: Outer[Inner[U]]) -> Outer[Inner[U]]:\n",
        "        return o\n",
        "trait FixedNested:\n",
        "    fn read(self, o: Outer[Inner[int]]) -> int\n",
        "        requires o.tag >= 0\n",
        "        ensures result >= o.tag\n",
        "struct Direct:\n",
        "    base: int\n",
        "impl FixedNested for Direct:\n",
        "    fn read(self, o: Outer[Inner[int]]) -> int:\n",
        "        return o.tag\n",
        "fn main():\n",
        "    let reader = Reader { base: 0 }\n",
        "    let holder: Holder[int] = Holder { base: 0 }\n",
        "    let direct = Direct { base: 0 }\n",
        "    let o = Outer { tag: 1, item: Inner { value: 3 } }\n",
        "    print(reader.read(o))\n",
        "    print(holder.read(o))\n",
        "    print(direct.read(o))\n",
        "    let first = Outer { tag: 1, item: Inner { value: 3 } }\n",
        "    print(reader.pass(move first).tag)\n",
        "    let second = Outer { tag: 1, item: Inner { value: 3 } }\n",
        "    print(holder.pass(move second).tag)\n",
    );
    assert_eq!(
        run_parity("trait_contract_nested_generic_field", source),
        "1\n1\n1\n1\n1\n"
    );
}

#[test]
fn trait_contracts_reject_dependent_generic_struct_fields_and_self_fields() {
    let dependent_param = checked(concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Band[T]:\n",
        "    fn pick(self, b: Box[T]) -> int\n",
        "        requires b.value > 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&dependent_param).contains(&"E2032".to_owned()),
        "{:?}",
        dependent_param.diagnostics
    );
    let dependent_result = checked(concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Band[T]:\n",
        "    fn pick(self, b: Box[T]) -> Box[T]\n",
        "        ensures result.value >= 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&dependent_result).contains(&"E2032".to_owned()),
        "{:?}",
        dependent_result.diagnostics
    );
    let self_field = checked(concat!(
        "struct Box[T]:\n",
        "    tag: int\n",
        "    value: T\n",
        "trait Band:\n",
        "    fn pick(self) -> int\n",
        "        requires self.tag >= 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&self_field).contains(&"E2032".to_owned()),
        "{:?}",
        self_field.diagnostics
    );
    let nested_dependent = checked(concat!(
        "struct Inner[T]:\n",
        "    value: T\n",
        "struct Outer[T]:\n",
        "    tag: int\n",
        "    item: T\n",
        "trait Band[T]:\n",
        "    fn pick(self, o: Outer[Inner[T]]) -> int\n",
        "        requires o.item.value > 0\n",
        "fn main():\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&nested_dependent).contains(&"E2032".to_owned()),
        "{:?}",
        nested_dependent.diagnostics
    );
}

#[test]
fn trait_contracts_preserve_old_and_result_symbol_mapping() {
    let source = concat!(
        "trait Increment:\n",
        "    fn bump(self, delta: int) -> int\n",
        "        requires delta >= 0\n",
        "        ensures result == old(delta) + 1\n",
        "struct Inc:\n",
        "    base: int\n",
        "impl Increment for Inc:\n",
        "    fn bump(self, amount: int) -> int:\n",
        "        ensures result == old(amount) + 1\n",
        "        return amount + 1\n",
        "fn main():\n",
        "    let inc = Inc { base: 0 }\n",
        "    print(inc.bump(4))\n",
    );
    assert_eq!(run_parity("trait_old_contract", source), "5\n");
}

#[test]
fn trait_contracts_allow_fixed_fields_of_concrete_struct_parameters() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int\n",
        "trait Band:\n",
        "    fn clamp(self, p: Point) -> int\n",
        "        requires p.x >= 0\n",
        "        ensures result >= p.x\n",
        "struct Reader:\n",
        "    base: int\n",
        "impl Band for Reader:\n",
        "    fn clamp(self, point: Point) -> int:\n",
        "        return self.base + point.x\n",
        "fn main():\n",
        "    let reader = Reader { base: 4 }\n",
        "    print(reader.clamp(Point { x: 3, y: 9 }))\n",
    );
    assert_eq!(run_parity("trait_contract_field", source), "7\n");
}

#[test]
fn visible_concrete_and_generic_trait_impls_are_ambiguous() {
    let mixed = checked(concat!(
        "trait A:\n    fn m(self) -> int\n",
        "trait B:\n    fn m(self) -> int\n",
        "struct Box[T]:\n    value: T\n",
        "impl A for Box[int]:\n    fn m(self) -> int:\n        return 1\n",
        "impl[T] B for Box[T]:\n    fn m(self) -> int:\n        return 2\n",
        "fn main():\n    let b = Box { value: 5 }\n    print(b.m())\n",
    ));
    assert_eq!(codes(&mixed), ["E2031"], "{:?}", mixed.diagnostics);
    let generic = checked(concat!(
        "trait A:\n    fn m(self) -> int\n",
        "trait B:\n    fn m(self) -> int\n",
        "struct Box[T]:\n    value: T\n",
        "impl[T] A for Box[T]:\n    fn m(self) -> int:\n        return 1\n",
        "impl[T] B for Box[T]:\n    fn m(self) -> int:\n        return 2\n",
        "fn main():\n    let b = Box { value: 5 }\n    print(b.m())\n",
    ));
    assert_eq!(codes(&generic), ["E2031"], "{:?}", generic.diagnostics);
}

#[test]
fn generic_impl_self_bounds_resolve_to_the_target_pattern() {
    let source = concat!(
        "trait Probe[T]:\n    fn probe(self) -> int\n",
        "trait Marker:\n    fn mark(self) -> int\n",
        "trait Nested:\n    fn nested(self) -> int\n",
        "trait Base[P]:\n    fn check(self) -> int\n",
        "trait Derived[P: Base[Self]]:\n    fn derived(self) -> int\n",
        "struct Box[T]:\n    value: T\nstruct Wrap[T]:\n    value: T\n",
        "struct S:\n    n: int\n",
        "impl Probe[Box[S]] for S:\n    fn probe(self) -> int:\n        return 7\n",
        "impl Probe[Box[Box[S]]] for S:\n    fn probe(self) -> int:\n        return 8\n",
        "impl[T: Probe[Self]] Marker for Box[T]:\n    fn mark(self) -> int:\n",
        "        return self.value.probe()\n",
        "impl[T: Probe[Box[Self]]] Nested for Box[T]:\n    fn nested(self) -> int:\n",
        "        return self.value.probe()\n",
        "impl Base[Wrap[int]] for int:\n    fn check(self) -> int:\n        return 9\n",
        "impl[T: Base[Self]] Derived[T] for Wrap[T]:\n    fn derived(self) -> int:\n",
        "        return self.value.check()\n",
        "fn main():\n    let b = Box { value: S { n: 1 } }\n",
        "    print(b.mark())\n    print(b.nested())\n",
        "    let w = Wrap { value: 4 }\n    print(w.derived())\n",
    );
    assert_eq!(run_parity("impl_self_bounds", source), "7\n8\n9\n");
    let unsatisfied = checked(&source.replace(
        "impl Probe[Box[Box[S]]] for S:\n    fn probe(self) -> int:\n        return 8\n",
        "",
    ));
    assert!(
        !unsatisfied
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unknown type `Self`")),
        "{:?}",
        unsatisfied.diagnostics
    );
    assert!(
        unsatisfied
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        unsatisfied.diagnostics
    );
    let missing_requirement = checked(&source.replace(
        "impl[T: Base[Self]] Derived[T] for Wrap[T]:",
        "impl[T] Derived[T] for Wrap[T]:",
    ));
    assert!(
        missing_requirement.diagnostics.iter().any(|d| {
            d.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED
                && d.message.contains("implementation requires `Base`")
        }),
        "{:?}",
        missing_requirement.diagnostics
    );
    assert!(
        !missing_requirement
            .diagnostics
            .iter()
            .any(|d| d.message.contains("unknown type `Self`")),
        "{:?}",
        missing_requirement.diagnostics
    );
}

#[test]
fn invalid_trait_impl_headers_emit_one_root_diagnostic() {
    let prefix = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Tag[A]:\n    fn tag(self) -> int\n",
        "struct Circle:\n    radius: int\nstruct Box[T]:\n    value: T\n",
        "enum Choice[T]:\n    Value(T)\n",
    );
    for (impl_block, code) in [
        (
            "impl Missing for Box[int]:\n    fn area(self) -> int:\n        return 1\n",
            "E2029",
        ),
        (
            "impl Tag for Box[int]:\n    fn tag(self) -> int:\n        return 1\n",
            "E2032",
        ),
        (
            "impl Shape for Unknown:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl Shape for Circle[int]:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl Shape for Choice[int]:\n    fn area(self) -> int:\n        return 1\n",
            "E2029",
        ),
        (
            "impl[T] Shape for Box[T]:\n    fn area() -> int:\n        return 1\n",
            "E2029",
        ),
        (
            "impl Shape for void:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl Shape for Choice[int, string]:\n    fn area(self) -> int:\n        return 1\n",
            "E2032",
        ),
        (
            "impl[T] Shape for Choice[T]:\n    fn area(self) -> int:\n        return 1\n",
            "E2029",
        ),
        (
            "impl[T] Shape for Missing:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl[T] Shape for Box[Unknown]:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl[T] Shape for void:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
        (
            "impl[T] Shape for Self:\n    fn area(self) -> int:\n        return 1\n",
            "E2006",
        ),
    ] {
        let result = checked(&format!("{prefix}{impl_block}fn main():\n    print(0)\n"));
        assert_eq!(
            codes(&result),
            [code],
            "{impl_block}: {:?}",
            result.diagnostics
        );
    }
    let trait_argument = checked(concat!(
        "trait Tag[A]:\n    fn get(self) -> A\n",
        "struct S:\n    n: int\n",
        "impl Tag[Missing] for S:\n    fn get(self) -> int:\n        return 1\n",
        "fn main():\n    print(0)\n",
    ));
    assert_eq!(
        codes(&trait_argument),
        ["E2006"],
        "{:?}",
        trait_argument.diagnostics
    );
    let missing_target_bound = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "trait Marker:\n    fn mark(self) -> int\n",
        "impl[T] Marker for Box[T]:\n    fn mark(self) -> int:\n        return 1\n",
        "fn main():\n    print(0)\n",
    ));
    assert_eq!(
        codes(&missing_target_bound),
        ["E2030"],
        "{:?}",
        missing_target_bound.diagnostics
    );
}

#[test]
fn unsatisfied_generic_impl_bounds_report_only_the_bound_failure() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T]:\n    value: T\n",
        "impl[T: Shape] Shape for Box[T]:\n    fn area(self) -> int:\n        return self.value.area()\n",
        "fn measure[T: Shape](item: T) -> int:\n    return item.area()\n",
        "fn main():\n    let b = Box { value: 42 }\n",
        "    print(b.area())\n",
    );
    let direct = checked(source);
    assert_eq!(codes(&direct), ["E2030"], "{:?}", direct.diagnostics);
    let bounded = checked(&source.replace("print(b.area())", "print(measure(b))"));
    assert_eq!(codes(&bounded), ["E2030"], "{:?}", bounded.diagnostics);
}

#[test]
fn primitive_and_enum_receivers_use_the_same_resolved_trait_calls() {
    let source = concat!(
        "trait Score:\n    fn score(self) -> int\n",
        "enum Flag:\n    Yes\n    No\n",
        "impl Score for int:\n    fn score(self) -> int:\n        return self + 1\n",
        "impl Score for string:\n    fn score(self) -> int:\n",
        "        if self == \"abc\":\n            return 3\n        return 0\n",
        "impl Score for Flag:\n    fn score(self) -> int:\n        match self:\n",
        "            case Flag.Yes:\n                return 9\n",
        "            case Flag.No:\n                return 0\n",
        "trait Bump:\n    fn bump(mut self, by: int) -> int\n",
        "impl Bump for int:\n    fn bump(mut self, by: int) -> int:\n        return self + by\n",
        "impl Bump for Flag:\n    fn bump(mut self, by: int) -> int:\n        return by\n",
        "fn points[T: Score](x: T) -> int:\n    return x.score()\n",
        "fn main():\n    let n = 4\n    let s = \"abc\"\n    let f = Flag.Yes\n",
        "    print(n.score())\n    print(points(n))\n",
        "    print(s.score())\n    print(points(s))\n",
        "    print(f.score())\n    print(points(f))\n",
        "    var m = 3\n    var g = Flag.No\n    print(m.bump(2))\n    print(g.bump(4))\n",
    );
    assert_eq!(run_parity("score", source), "5\n5\n3\n3\n9\n9\n5\n4\n");
    for immutable in [
        source.replace("var m = 3", "let m = 3"),
        source.replace("var g = Flag.No", "let g = Flag.No"),
    ] {
        let result = checked(&immutable);
        assert_eq!(codes(&result), ["E2004"], "{:?}", result.diagnostics);
    }
    let duplicate = checked(concat!(
        "trait Score:\n    fn score(self) -> int\n",
        "impl Score for int:\n    fn score(self) -> int:\n        return 1\n",
        "impl Score for int:\n    fn score(self) -> int:\n        return 2\n",
        "fn main():\n    print(0)\n",
    ));
    assert_eq!(codes(&duplicate), ["E2029"], "{:?}", duplicate.diagnostics);
    assert!(duplicate.diagnostics[0].message.contains("duplicate"));
    assert_eq!(duplicate.diagnostics[0].related.len(), 1);
    let ambiguous = checked(&format!(
        "{source}trait Bonus:\n    fn score(self) -> int\nimpl Bonus for int:\n    fn score(self) -> int:\n        return 2\n"
    ));
    assert_eq!(codes(&ambiguous), ["E2031"]);
    let overlap = checked(concat!(
        "trait Combine:\n    fn add(mut self, other: Self) -> int\n",
        "impl Combine for int:\n    fn add(mut self, other: Self) -> int:\n        return self + other\n",
        "fn main():\n    var n = 1\n    print(n.add(n))\n",
    ));
    assert!(
        overlap
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::CONFLICTING_BORROW),
        "{:?}",
        overlap.diagnostics
    );
}

#[test]
fn trait_implementations_reject_sealed_and_compiler_known_targets() {
    for target in [
        "Arguments",
        "ProcessOutput",
        "JsonValue",
        "Child",
        "InputError",
        "JsonError",
        "FileError",
        "Option[int]",
        "Result[int, InputError]",
    ] {
        let source = format!(
            "trait Shape:\n    fn area(self) -> int\nimpl Shape for {target}:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n"
        );
        let result = checked(&source);
        assert_eq!(
            codes(&result),
            ["E2029"],
            "{target}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn generic_impl_dispatches_directly_and_through_bounds() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T]:\n    value: T\n",
        "struct Circle:\n    radius: int\n",
        "impl[T: Shape] Shape for Box[T]:\n    fn area(self) -> int:\n        return self.value.area()\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius * self.radius\n",
        "fn measure[T: Shape](x: T) -> int:\n    return x.area()\n",
        "fn forward[T: Shape](x: Box[T]) -> int:\n    return measure(x)\n",
        "fn main():\n    let b = Box { value: Circle { radius: 3 } }\n",
        "    print(b.area())\n    print(measure(b))\n    print(forward(b))\n",
        "    let nested = Box { value: b }\n    print(measure(nested))\n",
    );
    assert_eq!(run_parity("generic_impl", source), "9\n9\n9\n9\n");
    for bad in [
        source.replace("Circle { radius: 3 }", "42"),
        source.replace("impl[T: Shape]", "impl[T]"),
        source.replace("forward[T: Shape]", "forward[T]"),
    ] {
        let result = checked(&bad);
        assert!(
            codes(&result).contains(&"E2030".to_owned()),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn generic_impl_preserves_receiver_modes_and_trait_arguments() {
    let source = concat!(
        "trait Change:\n    fn bump(mut self, by: int) -> int\n",
        "trait Read[A]:\n    fn read(self) -> A\n",
        "struct Counter:\n    n: int\nstruct Box[T]:\n    value: T\n",
        "impl Change for Counter:\n    fn bump(mut self, by: int) -> int:\n",
        "        self.n = self.n + by\n        return self.n\n",
        "impl[T: Change] Change for Box[T]:\n    fn bump(mut self, by: int) -> int:\n",
        "        return self.value.bump(by)\n",
        "impl[T] Read[T] for Box[T]:\n    fn read(self) -> T:\n        return self.value\n",
        "fn change[T: Change](mut x: T) -> int:\n    return x.bump(2)\n",
        "fn number[T: Read[int]](x: T) -> int:\n    return x.read()\n",
        "fn main():\n    var b = Box { value: Counter { n: 1 } }\n",
        "    print(b.bump(4))\n    print(change(mut b))\n    print(b.value.n)\n",
        "    var n = Box { value: 7 }\n    print(n.read())\n    print(number(n))\n",
    );
    // Bounds cannot disambiguate an otherwise overlapping concrete impl.
    let conflict = checked(&format!(
        "{source}impl Change for Box[int]:\n    fn bump(mut self, by: int) -> int:\n        return by\n"
    ));
    assert!(
        conflict
            .diagnostics
            .iter()
            .any(|d| d.message.contains("overlapping"))
    );
    assert_eq!(run_parity("generic_mut_impl", source), "5\n7\n7\n7\n7\n");
    for (bad, code) in [
        (
            source.replace("var b =", "let b ="),
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        ),
        (
            source.replace(
                "return self.value.bump(by)",
                "self = self\n        return by",
            ),
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        ),
        (
            source.replace("fn read(self) -> T:", "fn read(self) -> int:"),
            DiagnosticCode::INVALID_TRAIT_IMPL,
        ),
        (
            source.replace("Read[int]", "Read[bool]").replace(
                "fn number[T: Read[bool]](x: T) -> int",
                "fn number[T: Read[bool]](x: T) -> bool",
            ),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
    ] {
        let result = checked(&bad);
        assert!(
            result.diagnostics.iter().any(|d| d.code == code),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn generic_impl_expansion_reuses_targets_and_respects_depth() {
    let mut source = String::from(concat!(
        "trait Value:\n    fn get(self) -> int\n",
        "struct Leaf:\n    n: int\nstruct Box[T]:\n    value: T\n",
        "struct Tagged[T: Value]:\n    value: T\n",
        "impl Value for Leaf:\n    fn get(self) -> int:\n        return self.n\n",
        "impl[T: Value] Value for Box[T]:\n    fn get(self) -> int:\n        return self.value.get()\n",
        "fn measure[T: Value](x: T) -> int:\n    return x.get()\n",
        "fn forward[T: Value](x: T) -> int:\n    return measure(x)\n",
        "fn main():\n    let b0 = Leaf { n: 5 }\n",
    ));
    for i in 0..64 {
        source.push_str(&format!("    let b{} = Box {{ value: b{i} }}\n", i + 1));
    }
    let result = checked(&format!(
        "{source}    print(b64.get())\n    print(b64.get())\n"
    ));
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    assert_eq!(result.info.generic_instances().len(), 64);
    source.push_str("    let b65 = Box { value: b64 }\n    print(b65.get())\n");
    let too_deep = checked(&source);
    let depth_codes = codes(&too_deep);
    assert!(!depth_codes.is_empty(), "{:?}", too_deep.diagnostics);
    assert!(
        depth_codes.iter().all(|code| code == "E2032"),
        "{:?}",
        too_deep.diagnostics
    );
    for (call, expected) in [("measure(b65)", 1), ("forward(b65)", 1)] {
        let bounded = checked(&source.replace("print(b65.get())", &format!("print({call})")));
        let codes = codes(&bounded);
        assert!(
            !codes.is_empty() && codes.iter().all(|code| code == "E2032"),
            "{call}: {:?}",
            bounded.diagnostics
        );
        assert_eq!(codes.len(), expected, "{call}: {:?}", bounded.diagnostics);
    }
    let annotated = checked(&source.replace(
        "print(b65.get())",
        "let tagged = Tagged { value: b65 }\n    print(tagged.value.get())",
    ));
    let annotated_codes = codes(&annotated);
    assert!(
        !annotated_codes.is_empty() && annotated_codes.iter().all(|code| code == "E2032"),
        "{:?}",
        annotated.diagnostics
    );
}

#[test]
fn specialized_impl_and_generic_supertraits_use_concrete_layouts() {
    let source = concat!(
        "trait Base:\n    fn base(self) -> int\n",
        "trait Derived extends Base:\n    fn child(self) -> int\n",
        "struct Box[T]:\n    value: T\n",
        "impl Base for Box[int]:\n    fn base(self) -> int:\n        return self.value\n",
        "impl[T: Base] Derived for Box[Box[T]]:\n    fn child(self) -> int:\n        return self.value.value.base()\n",
        "impl[T] Base for Box[Box[T]]:\n    fn base(self) -> int:\n        return 2\n",
        "fn main():\n    let b = Box { value: 5 }\n    print(b.base())\n",
        "    let outer = Box { value: Box { value: b } }\n",
        "    print(outer.child())\n    print(outer.base())\n",
    );
    assert_eq!(run_parity("specialized_impl", source), "5\n5\n2\n");
    let missing = checked(&source.replace(
        "impl[T] Base for Box[Box[T]]:\n    fn base(self) -> int:\n        return 2\n",
        "",
    ));
    assert!(
        missing
            .diagnostics
            .iter()
            .any(|d| d.message.contains("requires `Base`")),
        "{:?}",
        missing.diagnostics
    );
}

#[test]
fn impl_coherence_shares_one_substitution_across_the_header() {
    let prefix = concat!(
        "trait Tag[A]:\n    fn tag(self) -> int\n",
        "struct Pair[A, B]:\n    a: A\n    b: B\n",
        "impl[T] Tag[T] for Pair[T, int]:\n    fn tag(self) -> int:\n        return 1\n",
    );
    for (header, overlap) in [
        ("impl[U] Tag[bool] for Pair[bool, U]", true),
        ("impl[U: Tag[int]] Tag[U] for Pair[U, int]", true),
        ("impl Tag[int] for Pair[int, int]", true),
        ("impl[U] Tag[int] for Pair[bool, U]", false),
        ("impl[U] Tag[Option[U]] for Pair[U, int]", false),
        ("impl[U] Tag[U] for Pair[Option[U], int]", false),
        ("impl Tag[int] for Pair[int, bool]", false),
    ] {
        let source = format!(
            "{prefix}{header}:\n    fn tag(self) -> int:\n        return 2\nfn main():\n    print(0)\n"
        );
        let result = checked(&source);
        if overlap {
            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.code == DiagnosticCode::INVALID_TRAIT_IMPL
                        && d.message.contains("overlapping")),
                "{header}: {:?}",
                result.diagnostics
            );
        } else {
            assert!(
                result.diagnostics.is_empty(),
                "{header}: {:?}",
                result.diagnostics
            );
        }
    }
}

#[test]
fn inherited_method_lookup_deduplicates_diamonds_in_bound_order() {
    let source = concat!(
        "trait Base[A]:\n    fn get(self) -> A\n",
        "trait Left extends Base[int]:\n    fn left(self) -> int\n",
        "trait Right extends Base[int]:\n    fn right(self) -> int\n",
        "trait Other:\n    fn get(self) -> int\n",
        "fn read[T: Left + Right](x: T) -> int:\n    return x.get()\n",
    );
    let result = checked(source);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let ambiguous = checked(&source.replace("Left + Right", "Left + Right + Other"));
    assert_eq!(codes(&ambiguous), ["E2031"]);
    assert!(ambiguous.diagnostics[0].message.ends_with("Base, Other"));
}

#[test]
fn bounded_type_parameters_call_trait_methods() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n    fn bump(mut self, delta: int) -> int\n",
        "trait Named:\n    fn label(self) -> int\n",
        "trait Base:\n    fn base(self) -> int\n",
        "trait Derived extends Base:\n    fn derived(self) -> int\n",
        "trait Convert[T]:\n    fn convert(self) -> T\n",
        "struct Circle:\n    radius: int\n",
        "struct Other:\n    n: int\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius * self.radius\n",
        "    fn bump(mut self, delta: int) -> int:\n        self.radius = self.radius + delta\n        return self.radius\n",
        "impl Named for Circle:\n    fn label(self) -> int:\n        return self.radius + 1\n",
        "impl Convert[int] for Circle:\n    fn convert(self) -> int:\n        return self.radius\n",
        "impl Base for Other:\n    fn base(self) -> int:\n        return self.n\n",
        "impl Derived for Other:\n    fn derived(self) -> int:\n        return self.n + 1\n",
        "fn measure[T: Shape](x: T) -> int:\n    return x.area()\n",
        "fn change[T: Shape](mut x: T, delta: int) -> int:\n    return x.bump(delta)\n",
        "fn describe[T: Shape + Named](x: T) -> int:\n    let area = x.area()\n    let label = x.label()\n    return area + label\n",
        "fn convert[T: Convert[int]](x: T) -> int:\n    return x.convert()\n",
        "fn call_base[T: Derived](x: T) -> int:\n    return x.base()\n",
        "fn main():\n    var c = Circle { radius: 3 }\n",
        "    print(measure(c))\n    print(change(mut c, 2))\n",
        "    print(describe(c))\n    print(convert(c))\n",
        "    let o = Other { n: 6 }\n    print(call_base(o))\n",
    );
    assert_eq!(run_parity("bound_methods", source), "9\n5\n31\n5\n6\n");

    for (source, code) in [
        (
            "trait Shape:\n    fn area(self) -> int\nfn bad[T](x: T) -> int:\n    return x.area()\nfn main():\n    print(0)\n",
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            "trait Left:\n    fn value(self) -> int\ntrait Right:\n    fn value(self) -> int\nfn bad[T: Left + Right](x: T) -> int:\n    return x.value()\nfn main():\n    print(0)\n",
            DiagnosticCode::AMBIGUOUS_METHOD,
        ),
        (
            "trait Shape:\n    fn bump(mut self, delta: int) -> int\nfn bad[T: Shape](x: T) -> int:\n    return x.bump(1)\nfn main():\n    print(0)\n",
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        ),
        (
            "trait Shape:\n    fn bump(self, delta: int) -> int\nfn bad[T: Shape](x: T) -> int:\n    return x.bump(true)\nfn main():\n    print(0)\n",
            DiagnosticCode::TYPE_MISMATCH,
        ),
    ] {
        let result = checked(source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn bounded_methods_support_void_and_result_void_returns() {
    let source = concat!(
        "trait Counter:\n    fn bump(mut self)\n    fn reset(mut self) -> void\n    fn fail(self) -> Result[void, string]\n",
        "struct C:\n    n: int\n",
        "impl Counter for C:\n",
        "    fn bump(mut self):\n        self.n = self.n + 1\n",
        "    fn reset(mut self) -> void:\n        self.n = 0\n",
        "    fn fail(self) -> Result[void, string]:\n        return Result.Err(\"bad\")\n",
        "fn step[T: Counter](mut x: T):\n    x.bump()\n",
        "fn clear[T: Counter](mut x: T):\n    x.reset()\n",
        "fn check[T: Counter](x: T) -> string:\n",
        "    match x.fail():\n        case Result.Ok:\n            return \"ok\"\n",
        "        case Result.Err(e):\n            return e\n",
        "fn main():\n    var c = C { n: 0 }\n    step(mut c)\n    print(c.n)\n",
        "    clear(mut c)\n    print(c.n)\n    print(check(c))\n",
    );
    assert_eq!(run_parity("void_methods", source), "1\n0\nbad\n");

    let result = checked(concat!(
        "trait Counter:\n    fn bump(mut self)\n",
        "struct C:\n    n: int\n",
        "impl Counter for C:\n    fn bump(mut self):\n        self.n = self.n + 1\n",
        "fn bad[T: Counter](mut x: T) -> int:\n    return x.bump()\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::TYPE_MISMATCH
                && diagnostic.message.contains("void function as a statement")
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn bounded_method_calls_participate_in_borrow_overlap_checks() {
    let merge = checked(concat!(
        "trait Combine:\n    fn merge(mut self, other: Self) -> int\n",
        "struct C:\n    n: int\n",
        "impl Combine for C:\n    fn merge(mut self, other: Self) -> int:\n",
        "        self.n = self.n + other.n\n        return self.n\n",
        "fn bad[T: Combine](mut x: T) -> int:\n    return x.merge(x)\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        merge
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::CONFLICTING_BORROW),
        "{:?}",
        merge.diagnostics
    );

    let nested = checked(concat!(
        "trait Shape:\n    fn bump(mut self, delta: int) -> int\n",
        "struct C:\n    n: int\n",
        "impl Shape for C:\n    fn bump(mut self, delta: int) -> int:\n",
        "        self.n = self.n + delta\n        return self.n\n",
        "fn combine[A, B](a: A, b: B) -> int:\n    return 1\n",
        "fn bad[T: Shape](mut x: T) -> int:\n    return combine(x, x.bump(1))\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        nested
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::CONFLICTING_BORROW),
        "{:?}",
        nested.diagnostics
    );
}

#[test]
fn bounded_method_calls_accept_field_receivers() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Maker:\n    fn remade(self) -> Self\n",
        "struct C:\n    n: int\n",
        "impl Shape for C:\n    fn area(self) -> int:\n        return self.n\n",
        "impl Maker for C:\n    fn remade(self) -> Self:\n        return C { n: self.n + 1 }\n",
        "struct Holder[T]:\n    item: T\n",
        "fn area_of[T: Shape](h: Holder[T]) -> int:\n    return h.item.area()\n",
        "fn chained[T: Maker + Shape](x: T) -> int:\n    return x.remade().area()\n",
        "fn main():\n    let h = Holder { item: C { n: 4 } }\n    print(area_of(h))\n",
        "    let c = C { n: 4 }\n    print(chained(c))\n",
    );
    assert_eq!(run_parity("field_receiver", source), "4\n5\n");
}

#[test]
fn generic_struct_and_enum_constructions_check_bounds() {
    let preamble = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Circle:\n    radius: int\n",
        "struct Plain:\n    n: int\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "enum Choice[T: Shape]:\n    Empty\n    Value(T)\n",
    );
    let source = format!(
        "{preamble}fn main():\n    let c = Circle {{ radius: 3 }}\n    let b = Box {{ value: c }}\n    print(b.value.radius)\n    let opt: Choice[Circle] = Choice.Value(Circle {{ radius: 4 }})\n    match opt:\n        case Choice.Empty:\n            print(0)\n        case Choice.Value(v):\n            print(v.radius)\n"
    );
    assert_eq!(run_parity("aggregate_bounds", &source), "3\n4\n");
    for body in [
        "fn main():\n    let p = Plain { n: 1 }\n    let b = Box { value: p }\n",
        "fn main():\n    let b: Box[Plain] = Box { value: Plain { n: 1 } }\n",
        "fn main():\n    let c: Choice[Plain] = Choice.Empty\n",
        "fn main():\n    let c = Choice.Value(Plain { n: 1 })\n",
    ] {
        let source = format!("{preamble}{body}");
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
    let trait_use = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Plain:\n    n: int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "trait Holder:\n    fn get(self) -> Box[Plain]\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        trait_use
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        trait_use.diagnostics
    );
    let unused = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Plain:\n    n: int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "fn unused[U](p: U) -> int:\n    let b = Box { value: p }\n    return 1\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        unused
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        unused.diagnostics
    );
    let forward = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "fn forward[T: Shape](p: T) -> int:\n    let b = Box { value: p }\n    return 1\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(!forward.has_errors(), "{:?}", forward.diagnostics);
    let trait_symbolic = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "trait Holder[T]:\n    fn get(self) -> Box[T]\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        trait_symbolic
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        trait_symbolic.diagnostics
    );
    let trait_symbolic_ok = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "trait Holder[T: Shape]:\n    fn get(self) -> Box[T]\n",
        "fn unused[U: Shape](b: Box[U]) -> int:\n    return 0\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        !trait_symbolic_ok.has_errors(),
        "{:?}",
        trait_symbolic_ok.diagnostics
    );
    let local_annotation = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "fn unused[U](x: U) -> int:\n    let b: Box[U] = x\n    return 1\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        local_annotation
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        local_annotation.diagnostics
    );
}

#[test]
fn bounded_generic_types_work_in_signatures_fields_and_impl_headers() {
    let source = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Convert[T]:\n    fn convert(self) -> T\n",
        "struct Circle:\n    radius: int\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "struct Holder:\n    b: Box[Circle]\n",
        "enum Maybe:\n    Value(Box[Circle])\n",
        "struct Outer:\n    n: int\n    fn measure(self, b: Box[Circle]) -> int:\n",
        "        return b.value.radius\n",
        "struct S:\n    x: int\n",
        "impl Convert[Box[Circle]] for S:\n",
        "    fn convert(self) -> Box[Circle]:\n",
        "        return Box { value: Circle { radius: self.x } }\n",
        "fn top(b: Box[Circle]) -> Box[Circle]:\n    return b\n",
        "fn use[T: Shape](b: Box[T]) -> int:\n    return 1\n",
        "fn main():\n",
        "    let h = Holder { b: Box { value: Circle { radius: 4 } } }\n",
        "    print(h.b.value.radius)\n",
        "    match Maybe.Value(Box { value: Circle { radius: 5 } }):\n",
        "        case Maybe.Value(v):\n            print(v.value.radius)\n",
        "    let o = Outer { n: 1 }\n",
        "    print(o.measure(Box { value: Circle { radius: 6 } }))\n",
        "    let s = S { x: 7 }\n    let converted = s.convert()\n",
        "    print(converted.value.radius)\n",
        "    let top_value = top(Box { value: Circle { radius: 8 } })\n",
        "    print(top_value.value.radius)\n    print(use(top_value))\n",
    );
    assert_eq!(
        run_parity("bounded_positions", source),
        "4\n5\n6\n7\n8\n1\n"
    );
    let bad = checked(concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Plain:\n    n: int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "fn measure(b: Box[Plain]) -> int:\n    return 0\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        bad.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        bad.diagnostics
    );
}

#[test]
fn trait_headers_validate_generic_template_bounds() {
    let base = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "struct Plain:\n    n: int\n",
        "struct Box[T: Shape]:\n    value: T\n",
        "trait Base[U]:\n    fn id(self) -> int\n",
        "trait StrictBase[U: Shape]:\n    fn sid(self) -> int\n",
    );
    for source in [
        format!(
            "{base}trait Derived extends Base[Box[Plain]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived[T] extends Base[Box[T]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived extends Base[Box[Self]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived[T: Base[Box[Self]]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived[T: StrictBase[Plain]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!("{base}fn unused[U](b: Box[U]) -> int:\n    return 0\nfn main():\n    print(0)\n"),
    ] {
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
    for source in [
        format!(
            "{base}trait Derived[T: Shape] extends Base[Box[T]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived extends Shape + Base[Box[Self]]:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
        format!(
            "{base}trait Derived[T: Base[Box[Self]]] extends Shape:\n    fn extra(self) -> int\nfn main():\n    print(0)\n"
        ),
    ] {
        let result = checked(&source);
        assert!(
            !result.has_errors(),
            "{source:?} -> {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn self_dependent_trait_parameter_bounds_are_not_rejected() {
    let declarations = concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived[T: Base[Self]]:\n    fn child(self) -> T\n",
        "trait Holder[V: Derived[S]]:\n    fn holder(self) -> int\n",
        "struct S:\n    n: int\n",
    );
    let result = checked(declarations);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.contains("unknown type `Self`")),
        "{:?}",
        result.diagnostics
    );

    let source = concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived[T: Base[Self]]:\n    fn child(self) -> T\n",
        "trait Other[U]:\n    fn other(self) -> U\n",
        "trait Strict[T: Other[Self]]:\n    fn strict(self) -> T\n",
        "trait Combined extends Strict[Self] + Other[Self]:\n    fn combined(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Base[S] for S:\n    fn base(self) -> S:\n        return self\n",
        "impl Derived[S] for S:\n    fn child(self) -> S:\n        return self\n",
        "impl Other[S] for S:\n    fn other(self) -> S:\n        return self\n",
        "impl Strict[S] for S:\n    fn strict(self) -> S:\n        return self\n",
        "impl Combined for S:\n    fn combined(self) -> int:\n        return self.n\n",
        "fn needs[U: Derived[S]](x: U) -> int:\n    return 1\n",
        "fn needs_combined[U: Combined](x: U) -> int:\n    return 2\n",
        "fn main():\n    let s = S { n: 3 }\n",
        "    print(needs(s))\n    print(needs_combined(s))\n",
    );
    assert_eq!(run_parity("self_dependent_bounds", source), "1\n2\n");

    let bad = checked(concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived[T: Base[Self]]:\n    fn child(self) -> T\n",
        "struct S:\n    n: int\n",
        "struct Plain:\n    n: int\n",
        "impl Base[S] for S:\n    fn base(self) -> S:\n        return self\n",
        "impl Derived[S] for S:\n    fn child(self) -> S:\n        return self\n",
        "fn needs[U: Derived[S]](x: U) -> int:\n    return 1\n",
        "fn main():\n    let p = Plain { n: 1 }\n    print(needs(p))\n",
    ));
    assert!(
        bad.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED),
        "{:?}",
        bad.diagnostics
    );
}

#[test]
fn recursive_generic_bounds_report_without_overflow() {
    let result = checked(concat!(
        "trait Show[U]:\n    fn show(self) -> int\n",
        "struct Box[T: Show[Box[T]]]:\n    value: T\n",
        "fn main():\n    let b: Box[int] = Box { value: 1 }\n    print(0)\n",
    ));
    assert!(!result.diagnostics.is_empty(), "expected a diagnostic");
}

#[test]
fn trait_bounds_accept_satisfied_types_and_reject_unsatisfied() {
    let preamble = concat!(
        "trait Shape:\n    fn area(self) -> int\n",
        "trait Named:\n    fn name(self) -> int\n",
        "trait Convert[T]:\n    fn convert(self) -> T\n",
        "struct Circle:\n    radius: int\n",
        "struct Plain:\n    n: int\n",
        "struct OnlyShape:\n    n: int\n",
        "impl Shape for Circle:\n    fn area(self) -> int:\n        return self.radius * self.radius\n",
        "impl Named for Circle:\n    fn name(self) -> int:\n        return self.radius\n",
        "impl Convert[int] for Circle:\n    fn convert(self) -> int:\n        return self.radius\n",
        "impl Shape for OnlyShape:\n    fn area(self) -> int:\n        return self.n\n",
        "fn measure[T: Shape](x: T) -> int:\n    return 1\n",
        "fn describe[T: Shape + Named](x: T) -> int:\n    return 2\n",
        "fn convert[T: Convert[int]](x: T) -> int:\n    return 3\n",
    );
    let source = format!(
        "{preamble}fn main():\n    let c = Circle {{ radius: 3 }}\n    print(measure(c))\n    print(describe(c))\n    print(convert(c))\n"
    );
    assert_eq!(run_parity("bounds", &source), "1\n2\n3\n");

    let cases = [
        (
            format!("{preamble}fn main():\n    print(measure(Plain {{ n: 1 }}))\n"),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            format!("{preamble}fn main():\n    print(describe(OnlyShape {{ n: 1 }}))\n"),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            format!(
                "{preamble}fn outer[T](x: T) -> int:\n    return measure(x)\nfn main():\n    print(outer(Plain {{ n: 1 }}))\n"
            ),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            format!(
                "{preamble}fn wrong[T: Convert[string]](x: T) -> int:\n    return 0\nfn main():\n    let c = Circle {{ radius: 3 }}\n    print(wrong(c))\n"
            ),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
        (
            "fn bad[T: Missing](x: T) -> int:\n    return 0\nfn main():\n    print(0)\n".to_owned(),
            DiagnosticCode::INVALID_GENERIC,
        ),
        (
            "fn show[T: Equatable](x: T) -> int:\n    return 0\nfn main():\n    print(show(1.5))\n"
                .to_owned(),
            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
        ),
    ];
    for (source, code) in cases {
        let result = checked(&source);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "expected {code:?} for {source:?}, got {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn trait_implementations_require_supertrait_implementations() {
    let missing = checked(concat!(
        "trait Base:\n    fn base(self) -> int\n",
        "trait Derived extends Base:\n    fn child(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Derived for S:\n    fn child(self) -> int:\n        return self.n\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        missing.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL
                && diagnostic
                    .message
                    .contains("missing implementation of supertrait `Base`")
        }),
        "{:?}",
        missing.diagnostics
    );
    let transitive = checked(concat!(
        "trait Base:\n    fn base(self) -> int\n",
        "trait Mid extends Base:\n    fn mid(self) -> int\n",
        "trait Leaf extends Mid:\n    fn leaf(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Leaf for S:\n    fn leaf(self) -> int:\n        return self.n\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        transitive.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL
                && diagnostic
                    .message
                    .contains("missing implementation of supertrait `Mid`")
        }),
        "{:?}",
        transitive.diagnostics
    );
    assert!(
        transitive.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL
                && diagnostic
                    .message
                    .contains("missing implementation of supertrait `Base`")
        }),
        "{:?}",
        transitive.diagnostics
    );
    let wrong = checked(concat!(
        "trait Base[T]:\n    fn base(self) -> T\n",
        "trait Derived extends Base[int]:\n    fn child(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Base[string] for S:\n    fn base(self) -> string:\n        return \"x\"\n",
        "impl Derived for S:\n    fn child(self) -> int:\n        return self.n\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        wrong.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL
                && diagnostic
                    .message
                    .contains("missing implementation of supertrait `Base[int]`")
        }),
        "{:?}",
        wrong.diagnostics
    );
    let source = concat!(
        "trait Base:\n    fn base(self) -> int\n",
        "trait Mid extends Base:\n    fn mid(self) -> int\n",
        "trait Leaf extends Mid:\n    fn leaf(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Base for S:\n    fn base(self) -> int:\n        return self.n\n",
        "impl Mid for S:\n    fn mid(self) -> int:\n        return self.n + 1\n",
        "impl Leaf for S:\n    fn leaf(self) -> int:\n        return self.n + 2\n",
        "fn main():\n    let s = S { n: 4 }\n",
        "    print(s.base())\n    print(s.mid())\n    print(s.leaf())\n",
    );
    assert_eq!(run_parity("supertrait_dispatch", source), "4\n5\n6\n");
    let protocol = checked(concat!(
        "trait Named:\n    fn name(self) -> string\n",
        "trait Fingerprint extends Named + Equatable:\n    fn fingerprint(self) -> int\n",
        "trait Derived extends Fingerprint:\n    fn child(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Named for S:\n    fn name(self) -> string:\n        return \"s\"\n",
        "impl Fingerprint for S:\n    fn fingerprint(self) -> int:\n        return self.n\n",
        "impl Derived for S:\n    fn child(self) -> int:\n        return self.n\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        protocol.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT_IMPL
                && diagnostic.message.contains("Equatable")
        }),
        "{:?}",
        protocol.diagnostics
    );
}

#[test]
fn supertrait_cycles_report_in_declaration_order() {
    let result = checked(concat!(
        "trait A extends B:\n    fn a(self) -> int\n",
        "trait B extends A:\n    fn b(self) -> int\n",
        "trait C extends D:\n    fn c(self) -> int\n",
        "trait D extends C:\n    fn d(self) -> int\n",
    ));
    let messages = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == DiagnosticCode::INVALID_TRAIT)
        .map(|diagnostic| diagnostic.message.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        vec![
            "supertrait cycle: A -> B -> A".to_owned(),
            "supertrait cycle: C -> D -> C".to_owned(),
        ]
    );
}

#[test]
fn inherited_signature_conflicts_ignore_parameter_names() {
    let source = concat!(
        "trait Left:\n    fn pick(self, x: int) -> int\n",
        "trait Right:\n    fn pick(self, y: int) -> int\n",
        "trait Both extends Left + Right:\n    fn pick(self, z: int) -> int\n",
        "struct S:\n    n: int\n",
        "impl Left for S:\n    fn pick(self, value: int) -> int:\n        return value\n",
        "impl Right for S:\n    fn pick(self, other: int) -> int:\n        return other\n",
        "impl Both for S:\n    fn pick(self, item: int) -> int:\n        return item\n",
        "fn main():\n    print(0)\n",
    );
    assert_eq!(run_parity("param_names", source), "0\n");
    let bad = checked(concat!(
        "trait Left:\n    fn pick(self, x: int) -> int\n",
        "trait Right:\n    fn pick(self, y: string) -> int\n",
        "trait Both extends Left + Right:\n    fn both(self) -> int\n",
        "fn main():\n    print(0)\n",
    ));
    assert!(
        bad.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_TRAIT
                && diagnostic.message.contains("conflicting signatures")
        }),
        "{:?}",
        bad.diagnostics
    );
}

#[test]
fn trait_impl_method_names_do_not_collide_in_hir() {
    let two_traits = concat!(
        "trait A:\n    fn value(self) -> int\n",
        "trait B:\n    fn value(self) -> int\n",
        "struct S:\n    total: int\n",
        "impl A for S:\n    fn value(self) -> int:\n        return 1\n",
        "impl B for S:\n    fn value(self) -> int:\n        return 2\n",
        "fn main():\n    print(0)\n",
    );
    assert_eq!(run_parity("two_traits_no_call", two_traits), "0\n");
    let generic_trait = concat!(
        "trait Convert[T]:\n    fn convert(self) -> int\n",
        "struct S:\n    n: int\n",
        "impl Convert[int] for S:\n    fn convert(self) -> int:\n        return 1\n",
        "impl Convert[string] for S:\n    fn convert(self) -> int:\n        return 2\n",
        "fn main():\n    print(0)\n",
    );
    assert_eq!(run_parity("generic_trait_two_args", generic_trait), "0\n");
    let ambiguous = check_pipeline(
        "ambiguous",
        concat!(
            "trait A:\n    fn value(self) -> int\n",
            "trait B:\n    fn value(self) -> int\n",
            "struct S:\n    total: int\n",
            "impl A for S:\n    fn value(self) -> int:\n        return 1\n",
            "impl B for S:\n    fn value(self) -> int:\n        return 2\n",
            "fn main():\n    let s = S { total: 0 }\n    print(s.value())\n",
        ),
    );
    assert!(
        ambiguous
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::AMBIGUOUS_METHOD),
        "{:?}",
        ambiguous.diagnostics
    );
    assert!(!ambiguous.internal, "{:?}", ambiguous.diagnostics);
}

#[test]
fn trait_impl_method_names_survive_module_merge() {
    let temp = std::env::temp_dir().join(format!("yom-trait-merge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("lib/src")).unwrap();
    fs::create_dir_all(temp.join("src")).unwrap();
    let manifest = "schema_version = 1\n[package]\nversion = \"0.1.0\"\n";
    fs::write(
        temp.join("lib/yom.toml"),
        format!("{manifest}name = \"shapes\"\nentry = \"src/lib.yom\"\n"),
    )
    .unwrap();
    fs::write(
        temp.join("yom.toml"),
        format!(
            "{manifest}name = \"app\"\nentry = \"src/main.yom\"\n[dependencies]\nshapes = {{ path = \"lib\" }}\n"
        ),
    )
    .unwrap();
    fs::write(
        temp.join("lib/src/lib.yom"),
        concat!(
            "trait A:\n    fn value(self) -> int\n",
            "trait B:\n    fn value(self) -> int\n",
            "struct S:\n    total: int\n",
            "impl A for S:\n    fn value(self) -> int:\n        return 1\n",
            "impl B for S:\n    fn value(self) -> int:\n        return 2\n",
            "pub fn count() -> int:\n    return 1\n",
        ),
    )
    .unwrap();
    let main = temp.join("src/main.yom");
    fs::write(
        &main,
        concat!("import shapes\n", "fn main():\n    print(shapes.count())\n",),
    )
    .unwrap();
    let exe = temp.join(if cfg!(windows) { "out.exe" } else { "out" });
    let built = build_file(&main, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let output = Command::new(&exe).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"1\n");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn trait_declarations_flow_through_the_driver() {
    let path = std::env::temp_dir().join(format!("yom-trait-{}.yom", std::process::id()));
    fs::write(
        &path,
        concat!(
            "trait Named:\n",
            "    fn name(self) -> string\n",
            "trait Greeter extends Named:\n",
            "    fn greet(self) -> string\n",
            "    fn rename(mut self, name: string) -> void\n",
            "        requires name != \"\"\n",
            "fn main():\n",
            "    print(\"ok\")\n",
        ),
    )
    .unwrap();
    let outcome = yom_driver::check_file(&path);
    fs::remove_file(path).unwrap();
    assert!(!outcome.internal, "{:?}", outcome.diagnostics);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
}
