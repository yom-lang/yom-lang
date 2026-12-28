//! Built-in name protection type tests (P3.25, ADR-014): struct and
//! enum declarations may not redefine any primitive type name
//! (`E2023`, via `Primitive::from_name`); fields, methods and locals
//! with primitive names stay legal; a user function hiding a built-in
//! keeps user checking and contract purity by resolved identity.

use yom_diagnostics::{DiagnosticCode, Severity};
use yom_lexer::lex;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, check_module};

fn check_full(source: &str) -> Vec<yom_diagnostics::Diagnostic> {
    let file = SourceFile::new(SourceId::from_index(0), "builtins.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    check_module(&parsed.module, &resolved.resolution).diagnostics
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

#[test]
fn every_primitive_name_is_rejected_for_struct_declarations() {
    for primitive in Primitive::ALL {
        let name = primitive.name();
        let source = format!("struct {name}:\n    value: int\nfn main():\n    let x = 1\n");
        let diagnostics = check_full(&source);
        assert_eq!(diagnostics.len(), 1, "{name}: {diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::BUILTIN_TYPE_REDEFINED,
            "{name}"
        );
        assert_eq!(diagnostic.code.as_str(), "E2023", "{name}");
        assert_eq!(diagnostic.severity, Severity::Error, "{name}");
        assert_eq!(span_text(&source, diagnostic), name, "{name}");
        assert!(
            diagnostic.message.contains("built-in type name"),
            "{name}: {}",
            diagnostic.message
        );
        assert!(
            diagnostic.message.contains("distinct"),
            "{name}: {}",
            diagnostic.message
        );
    }
}

#[test]
fn every_primitive_name_is_rejected_for_enum_declarations() {
    for primitive in Primitive::ALL {
        let name = primitive.name();
        let source = format!("enum {name}:\n    Empty\nfn main():\n    let x = 1\n");
        let diagnostics = check_full(&source);
        assert_eq!(diagnostics.len(), 1, "{name}: {diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code.as_str(), "E2023", "{name}");
        assert_eq!(span_text(&source, diagnostic), name, "{name}");
    }
}

#[test]
fn primitive_named_fields_methods_and_locals_stay_legal() {
    let diagnostics = check_full(concat!(
        "struct Holder:\n",
        "    int: int\n",
        "    string: string\n",
        "    fn len(self) -> int:\n",
        "        return self.int\n",
        "fn main():\n",
        "    let int = 5\n",
        "    let string = \"x\"\n",
        "    let holder = Holder { int: 1, string: \"y\" }\n",
        "    print(holder.len())\n",
        "    print(int)\n",
        "    print(string)\n",
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn user_print_keeps_user_signature_and_contract_purity() {
    // Ordinary position: the user `print` returns `x + 1`, so the
    // assertion type-checks (the built-in would return `void`).
    let diagnostics = check_full(concat!(
        "fn main():\n",
        "    assert print(4) == 5\n",
        "fn print(x: int) -> int:\n",
        "    return x + 1\n",
    ));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    // Contract position: still impure. Shadowing never dispatches by
    // spelling and never bypasses predicate purity.
    let diagnostics = check_full(concat!(
        "fn print(x: int) -> int:\n",
        "    return x + 1\n",
        "fn checked(x: int) -> int:\n",
        "    requires print(x) == 2\n",
        "    return x\n",
        "fn main():\n",
        "    let y = checked(1)\n",
    ));
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, DiagnosticCode::CONTRACT_NOT_PURE);
    assert_eq!(diagnostics[0].code.as_str(), "E2013");
}
