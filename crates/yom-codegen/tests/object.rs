//! Cranelift object-emission tests: host-native output (ELF on Linux,
//! COFF on Windows), entry wrappers and error paths. Format assertions
//! follow [`Target::host`] so the same suite runs on both release hosts.

mod common;

use common::{empty_verified, single_file_map, verified_with_sources};
use yom_codegen::{CodegenError, EntryPoint, ObjectFormat, Target, emit_object};
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, ConstValue, InstructionKind, LocalId, MirFunction, MirLocal, MirModule, Terminator,
    TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_types::Type;

fn assert_elf64_x86_64(bytes: &[u8]) {
    assert!(bytes.len() > 64, "object should not be tiny");
    assert_eq!(&bytes[0..4], b"\x7fELF", "ELF magic");
    assert_eq!(bytes[4], 2, "ELFCLASS64");
    assert_eq!(bytes[5], 1, "ELFDATA2LSB");
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 62, "EM_X86_64");
}

fn assert_coff64_amd64(bytes: &[u8]) {
    assert!(bytes.len() >= 20, "COFF header should fit");
    assert_eq!(
        u16::from_le_bytes([bytes[0], bytes[1]]),
        0x8664,
        "COFF AMD64"
    );
    let sections = u16::from_le_bytes([bytes[2], bytes[3]]);
    // An empty object may carry no sections; the COFF maximum is 96.
    assert!(sections <= 96, "section count {sections}");
    assert_eq!(u16::from_le_bytes([bytes[16], bytes[17]]), 0);
}

/// Asserts `bytes` is a well-formed object in the compiling host's format
/// (emit_object targets the host default). Panics on unsupported hosts,
/// where emission must already have failed before reaching an assertion.
fn assert_host_object(bytes: &[u8]) {
    match Target::host() {
        Some(host) => match host.object_format() {
            ObjectFormat::Elf => assert_elf64_x86_64(bytes),
            ObjectFormat::Coff => assert_coff64_amd64(bytes),
        },
        None => panic!("unsupported host: no object may be emitted"),
    }
}

/// Asserts the host entry symbol is present: `main` on Linux, `wmain`
/// on Windows (the Windows object also contains the substring `main`
/// inside `yom_fn_main`, so only `wmain` distinguishes the entry there;
/// symmetrically the Linux object must not export `wmain` at all).
fn assert_entry_symbol(bytes: &[u8]) {
    let Some(host) = Target::host() else {
        panic!("unsupported host: no object may be emitted");
    };
    match host {
        Target::LinuxX86_64 => {
            assert!(
                contains_bytes(bytes, b"main"),
                "Linux entry must export main"
            );
            assert!(
                !contains_bytes(bytes, b"wmain"),
                "Linux entry must not export wmain"
            );
        }
        Target::WindowsX86_64 => {
            assert!(
                contains_bytes(bytes, b"wmain"),
                "Windows entry must export wmain"
            );
        }
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn emits_host_object_for_minimal_main_function() {
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    let artifact = emit_object(&verified, EntryPoint::Main, &sources).expect("object emits");
    assert_host_object(&artifact.bytes);
    assert!(contains_bytes(&artifact.bytes, b"yom_fn_main"));
    assert_entry_symbol(&artifact.bytes);
}

#[test]
fn emits_objects_for_all_phase1_fixtures() {
    let fixtures = [
        "fn main():\n    return\n",
        "fn helper(a: int, b: int) -> int:\n    return a + b\nfn main():\n    print(helper(1, 2))\n",
        concat!(
            "fn fact(n: int) -> int:\n",
            "    if n <= 1:\n",
            "        return 1\n",
            "    return n * fact(n - 1)\n",
            "fn main() -> int:\n",
            "    return fact(5) - 120\n",
        ),
        concat!(
            "fn main():\n",
            "    let s = \"text\"\n",
            "    print(s)\n",
            "    print(s == \"text\")\n",
            "    print(1.5)\n",
            "    print(true)\n",
        ),
    ];
    for source in fixtures {
        let (sources, verified) = verified_with_sources(source);
        let artifact = emit_object(&verified, EntryPoint::Main, &sources)
            .unwrap_or_else(|error| panic!("object failed for source:\n{source}\n{error}"));
        assert_host_object(&artifact.bytes);
    }
}

#[test]
fn emits_test_entry_wrapper_objects() {
    let source = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "test \"one\":\n",
        "    assert add(1, 2) == 3\n",
        "test \"two\":\n",
        "    assert add(2, 2) == 4\n",
    );
    let (sources, verified) = verified_with_sources(source);
    for index in 0..2 {
        let artifact =
            emit_object(&verified, EntryPoint::Test(index), &sources).expect("test object emits");
        assert_host_object(&artifact.bytes);
        assert!(contains_bytes(
            &artifact.bytes,
            format!("yom_test_{index}").as_bytes()
        ));
    }
    let error = emit_object(&verified, EntryPoint::Test(9), &sources)
        .expect_err("missing test index must fail");
    assert!(matches!(error, CodegenError::MissingEntryPoint(_)));
}

#[test]
fn entry_none_emits_library_object_without_wrapper() {
    let (sources, verified) = verified_with_sources("fn helper() -> int:\n    return 7\n");
    let artifact =
        emit_object(&verified, EntryPoint::None, &sources).expect("library object emits");
    assert_host_object(&artifact.bytes);
    assert!(contains_bytes(&artifact.bytes, b"yom_fn_helper"));
}

#[test]
fn missing_main_is_reported_for_main_entry() {
    let (sources, verified) = verified_with_sources("fn helper() -> int:\n    return 1\n");
    let error =
        emit_object(&verified, EntryPoint::Main, &sources).expect_err("missing main must fail");
    assert!(matches!(error, CodegenError::MissingEntryPoint(_)));
    let diagnostic = error.to_diagnostic();
    assert_eq!(diagnostic.code, DiagnosticCode::CODEGEN_ERROR);
    assert!(diagnostic.message.contains("code generation failed"));
}

#[test]
fn empty_module_can_emit_object_without_entry() {
    let sources = single_file_map();
    let verified = empty_verified();
    let artifact = emit_object(&verified, EntryPoint::None, &sources).expect("empty object emits");
    assert_host_object(&artifact.bytes);
    assert!(emit_object(&verified, EntryPoint::Main, &sources).is_err());
}

#[test]
fn invalid_main_signature_is_rejected_before_object_emission() {
    let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 0).expect("span");
    let function = MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: vec![LocalId::from_index(0)],
        locals: vec![MirLocal {
            ty: Type::int(),
            name: "x".to_owned(),
            span: Some(span),
            mutable: false,
            is_param: true,
            is_borrowed: false,
            param_mode: yom_mir::ParamMode::Read,
        }],
        blocks: vec![BasicBlock {
            instructions: vec![yom_mir::Instruction {
                kind: InstructionKind::Const {
                    dest: LocalId::from_index(0),
                    value: ConstValue::Int(0),
                },
                span,
            }],
            terminator: Terminator {
                kind: TerminatorKind::Return { value: None },
                span,
            },
            span,
        }],
        return_type: Type::void(),
        span,
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let module = MirModule {
        enums: Vec::new(),
        structs: Vec::new(),
        functions: vec![function],
        tests: Vec::new(),
    };
    let verified = verify_module(&module).expect("MIR itself is structurally valid");
    let mut sources = SourceMap::new();
    sources.add_file("test.yom", "");
    let error = emit_object(&verified, EntryPoint::Main, &sources)
        .expect_err("main with parameters must be rejected");
    assert!(matches!(error, CodegenError::UnsupportedEntryPoint(_)));
}

#[test]
fn host_objects_emit_repeatedly_with_the_host_format() {
    let (sources, verified) = verified_with_sources(concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "fn main():\n",
        "    print(add(2, 3))\n",
    ));
    let first = emit_object(&verified, EntryPoint::Main, &sources).expect("first");
    let second = emit_object(&verified, EntryPoint::Main, &sources).expect("second");
    assert_host_object(&first.bytes);
    assert_host_object(&second.bytes);
    if Target::host() == Some(Target::LinuxX86_64) {
        // Byte-identical ELF is the preserved Linux determinism
        // guarantee; COFF repeated bytes are not part of the format
        // contract asserted here.
        assert_eq!(first.bytes, second.bytes);
    }
}

#[test]
fn main_and_test_wrappers_reference_startup_capture_and_release() {
    // ADR-029: both entry wrappers capture the raw snapshot before the
    // callee and release it before the leak check; the release/check
    // ordering itself is by construction in `emit_entry_wrapper` and
    // is exercised end-to-end by the runtime startup probes.
    let (sources, verified) = verified_with_sources("fn main():\n    print(\"hi\")\n");
    let main_object = emit_object(&verified, EntryPoint::Main, &sources).expect("main object");
    assert_host_object(&main_object.bytes);
    assert_entry_symbol(&main_object.bytes);
    for symbol in [
        b"yom_startup_capture".as_slice(),
        b"yom_startup_release".as_slice(),
        b"yom_check_leaks".as_slice(),
    ] {
        assert!(
            contains_bytes(&main_object.bytes, symbol),
            "main wrapper must reference {}",
            String::from_utf8_lossy(symbol)
        );
    }

    let (sources, verified) =
        verified_with_sources(concat!("test \"one\":\n", "    assert 1 == 1\n",));
    let test_object = emit_object(&verified, EntryPoint::Test(0), &sources).expect("test object");
    assert_host_object(&test_object.bytes);
    assert_entry_symbol(&test_object.bytes);
    assert!(
        contains_bytes(&test_object.bytes, b"yom_startup_capture"),
        "test wrapper must reference yom_startup_capture"
    );
    assert!(
        contains_bytes(&test_object.bytes, b"yom_startup_release"),
        "test wrapper must reference yom_startup_release"
    );
}

#[test]
fn library_object_references_no_startup_or_entry_wrapper() {
    let (sources, verified) = verified_with_sources(concat!(
        "fn main():\n",
        "    print(\"hi\")\n",
        "test \"one\":\n",
        "    assert 1 == 1\n",
    ));
    let artifact = emit_object(&verified, EntryPoint::None, &sources).expect("library object");
    assert_host_object(&artifact.bytes);
    assert!(
        !contains_bytes(&artifact.bytes, b"yom_startup_capture"),
        "EntryPoint::None must not reference yom_startup_capture"
    );
    assert!(
        !contains_bytes(&artifact.bytes, b"yom_startup_release"),
        "EntryPoint::None must not reference yom_startup_release"
    );
    assert!(
        !contains_bytes(&artifact.bytes, b"wmain"),
        "EntryPoint::None must not export a native entry wrapper"
    );
}

#[test]
fn runtime_import_symbols_are_referenced_by_emitted_objects() {
    let (sources, verified) = verified_with_sources(concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        print(\"a\\0b\")\n",
        "        print(\"a\\0b\" != \"a\")\n",
        "        print(i)\n",
        "        i += 1\n",
    ));
    let artifact = emit_object(&verified, EntryPoint::Main, &sources).expect("object");
    assert!(contains_bytes(&artifact.bytes, b"yom_print_int"));
    assert!(contains_bytes(&artifact.bytes, b"yom_print_string"));
    assert!(contains_bytes(&artifact.bytes, b"yom_string_different"));
    assert!(contains_bytes(&artifact.bytes, b"yom_trap"));
}

#[test]
fn codegen_errors_display_with_context() {
    let missing = CodegenError::MissingEntryPoint("main".to_owned());
    assert!(missing.to_string().contains("missing entry point"));
    let object = CodegenError::Object("bad".to_owned());
    assert!(object.to_string().contains("object emission error"));
}
