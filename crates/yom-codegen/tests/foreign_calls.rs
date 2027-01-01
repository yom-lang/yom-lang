//! Native foreign-call emission (ADR-034): a granted foreign call
//! emits a reachable import for the exact virtual symbol text and
//! calls `yom_string_len`; invalid virtual symbol text is rejected
//! as unsupported before any object is produced.

use std::collections::HashMap;

use yom_codegen::{CodegenError, EntryPoint, emit_object};
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, CallTarget, ForeignGrants, Instruction, InstructionKind, LocalId, MirEnum,
    MirEnumField, MirFunction, MirLocal, MirModule, MirVariant, Operand, ParamMode, Terminator,
    TerminatorKind, verify_module_with_grants,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceMap, SourceSpan};
use yom_types::{Layout, Primitive, Type};

const RESULT_SYM: usize = 77;
const SYMBOL: &str = "yom_bytecount_v1_count";

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn local(ty: Type, name: &str, mutable: bool) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn instr(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

/// LegacyCount grant bound to the fixed trusted canonical symbol
/// 77 for `Result[int, int]`, stated independently of the module
/// under test.
fn bound_grants(target: SourceSpan) -> ForeignGrants {
    ForeignGrants::new([target]).with_result_symbols(HashMap::from([(
        Primitive::Int,
        SymbolId::from_index(RESULT_SYM),
    )]))
}

fn foreign_module(target: SourceSpan) -> MirModule {
    MirModule {
        structs: Vec::new(),
        enums: vec![MirEnum {
            symbol: SymbolId::from_index(RESULT_SYM),
            name: "Result[int, int]".to_owned(),
            variants: vec![
                MirVariant {
                    name: "Ok".to_owned(),
                    discriminant: 0,
                    payload: vec![MirEnumField {
                        ty: Type::int(),
                        offset: 8,
                    }],
                },
                MirVariant {
                    name: "Err".to_owned(),
                    discriminant: 1,
                    payload: vec![MirEnumField {
                        ty: Type::int(),
                        offset: 8,
                    }],
                },
            ],
            copyable: true,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }],
        functions: vec![MirFunction {
            symbol: Some(SymbolId::from_index(0)),
            name: "emit_foreign".to_owned(),
            params: Vec::new(),
            locals: vec![
                local(Type::primitive(Primitive::String), "input", true),
                local(Type::Enum(SymbolId::from_index(RESULT_SYM)), "result", true),
            ],
            blocks: vec![BasicBlock {
                instructions: vec![
                    instr(InstructionKind::MakeString {
                        dest: lid(0),
                        value: "hi".to_owned(),
                    }),
                    instr(InstructionKind::Borrow {
                        arg_index: 0,
                        local: lid(0),
                    }),
                    instr(InstructionKind::Call {
                        dest: Some(lid(1)),
                        target: CallTarget::Foreign(target),
                        args: vec![Operand::Local(lid(0))],
                    }),
                    instr(InstructionKind::EndBorrow {
                        arg_index: 0,
                        local: lid(0),
                    }),
                ],
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: sp(),
                },
                span: sp(),
            }],
            return_type: Type::void(),
            span: sp(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        }],
        tests: Vec::new(),
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn granted_foreign_call_emits_symbol_and_string_len() {
    let mut sources = SourceMap::new();
    let file = sources.add_file("virtual.yom", SYMBOL);
    let target = SourceSpan::from_bounds(file, 0, SYMBOL.len()).expect("valid span");
    let verified = verify_module_with_grants(&foreign_module(target), None, &bound_grants(target))
        .expect("granted foreign call verifies");
    let artifact = emit_object(&verified, EntryPoint::None, &sources).expect("foreign call emits");
    assert!(
        contains_bytes(&artifact.bytes, SYMBOL.as_bytes()),
        "object must reference the exact foreign symbol import"
    );
    assert!(
        contains_bytes(&artifact.bytes, b"yom_string_len"),
        "object must reference yom_string_len for the byte length"
    );
}

#[test]
fn invalid_virtual_symbol_text_is_rejected_at_emission() {
    let mut sources = SourceMap::new();
    let file = sources.add_file("virtual.yom", "bad-symbol!");
    let target = SourceSpan::from_bounds(file, 0, "bad-symbol!".len()).expect("valid span");
    // The verifier grants by span only; symbol-text validation is
    // codegen's job (ADR-034), so emission must reject it.
    let verified = verify_module_with_grants(&foreign_module(target), None, &bound_grants(target))
        .expect("span-granted call verifies");
    let error = emit_object(&verified, EntryPoint::None, &sources)
        .expect_err("invalid symbol text must be rejected");
    assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    assert!(
        error.to_string().contains("valid v1 count symbol"),
        "{error}"
    );
}

#[test]
fn missing_binding_and_impostor_destination_never_reach_emission() {
    let target = {
        let mut sources = SourceMap::new();
        let file = sources.add_file("virtual.yom", SYMBOL);
        SourceSpan::from_bounds(file, 0, SYMBOL.len()).expect("valid span")
    };
    let mut impostor_module = foreign_module(target);
    let mut impostor = impostor_module.enums[0].clone();
    impostor.symbol = SymbolId::from_index(78);
    impostor_module.enums.push(impostor);
    impostor_module.functions[0].locals[1].ty = Type::Enum(SymbolId::from_index(78));

    // `emit_object` accepts only a `VerifiedMir` token, so a module
    // rejected here can never reach emission: neither the unbound
    // grant nor the bound grant with an equal-layout impostor
    // destination (clone 78 for trusted 77) produces a token.
    for (module, grants) in [
        (foreign_module(target), ForeignGrants::new([target])),
        (impostor_module, bound_grants(target)),
    ] {
        let diagnostics = verify_module_with_grants(&module, None, &grants)
            .expect_err("unbound or impostor destination must not verify");
        assert!(!diagnostics.is_empty(), "expected rejection diagnostics");
        for diagnostic in &diagnostics {
            assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
            assert_eq!(diagnostic.code.as_str(), "E9000");
        }
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("foreign call destination")
                    && diagnostic.span == Some(sp())
            }),
            "expected foreign call destination rejection, got {diagnostics:?}"
        );
    }
}
