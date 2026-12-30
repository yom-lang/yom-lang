//! Native foreign-call emission (ADR-034): a granted foreign call
//! emits a reachable import for the exact virtual symbol text and
//! calls `yom_string_len`; invalid virtual symbol text is rejected
//! as unsupported before any object is produced.

use yom_codegen::{CodegenError, EntryPoint, emit_object};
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
    let verified =
        verify_module_with_grants(&foreign_module(target), None, &ForeignGrants::new([target]))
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
    let verified =
        verify_module_with_grants(&foreign_module(target), None, &ForeignGrants::new([target]))
            .expect("span-granted call verifies");
    let error = emit_object(&verified, EntryPoint::None, &sources)
        .expect_err("invalid symbol text must be rejected");
    assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    assert!(
        error.to_string().contains("valid v1 count symbol"),
        "{error}"
    );
}
