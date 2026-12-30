//! Trait declaration checking (ADR-032, P4.04).

use std::fs;
use std::process::Command;

use yom_diagnostics::DiagnosticCode;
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

    let generic_cycle =
        checked("trait Loop[T] extends Loop[Option[T]]:\n    fn value(self) -> T\n");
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
            "trait Shape:\n    fn area(self) -> int\nstruct Box[T]:\n    value: T\nimpl[T] Shape for Box[T]:\n    fn area(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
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
