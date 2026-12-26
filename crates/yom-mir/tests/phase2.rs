//! Phase 2 MIR verifier and interpreter tests for owned heap values,
//! ownership instructions and leak detection.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, ConstValue, ExecutionOutcome, Instruction, InstructionKind, Interpreter, LocalId,
    MirFunction, MirLocal, MirModule, Operand, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(diagnostics.iter().all(|diagnostic| {
        diagnostic.code == DiagnosticCode::INVALID_MIR && diagnostic.message.contains("invalid MIR")
    }));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

fn phase2_source() -> &'static str {
    concat!(
        "struct S:\n",
        "    x: int\n",
        "fn main():\n",
        "    var s = S { x: 1 }\n",
        "    var xs: [int; 2] = [1, 2]\n",
        "    let c = clone(s)\n",
        "    print(s.x + xs[0] + c.x)\n",
    )
}

#[test]
fn lowers_phase2_instructions_and_verifies() {
    let module = lower_source(phase2_source());
    assert!(!module.structs.is_empty());
    let kinds: Vec<String> = module
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instructions.iter())
        .map(|instruction| format!("{:?}", instruction.kind))
        .collect();
    assert!(kinds.iter().any(|kind| kind.starts_with("StructAlloc")));
    assert!(kinds.iter().any(|kind| kind.starts_with("FieldStore")));
    assert!(kinds.iter().any(|kind| kind.starts_with("ArrayAlloc")));
    assert!(kinds.iter().any(|kind| kind.starts_with("IndexStore")));
    assert!(kinds.iter().any(|kind| kind.starts_with("IndexLoad")));
    assert!(kinds.iter().any(|kind| kind.starts_with("Clone")));
    verify_module(&module).expect("phase2 module verifies");
}

#[test]
fn verifier_rejects_unknown_struct_symbol_and_index_length_mismatch() {
    let module = lower_source(phase2_source());
    let mut unknown = module.clone();
    let function = &mut unknown.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::StructAlloc { struct_symbol, .. } = &mut instruction.kind {
                *struct_symbol = SymbolId::from_index(999);
                changed = true;
            }
        }
    }
    assert!(changed);
    expect_invalid(&unknown, "unknown symbol");

    let mut bad_length = module.clone();
    let function = &mut bad_length.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { length, .. } = &mut instruction.kind {
                *length += 1;
                changed = true;
                break;
            }
        }
        if changed {
            break;
        }
    }
    assert!(changed);
    expect_invalid(&bad_length, "index load length does not match array type");

    let mut bad_field_value = module;
    let function = &mut bad_field_value.functions[0];
    let mut changed = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::FieldStore { value, .. } = &mut instruction.kind {
                *value = Operand::Const(ConstValue::Bool(true));
                changed = true;
                break;
            }
        }
        if changed {
            break;
        }
    }
    assert!(changed);
    expect_invalid(&bad_field_value, "constant does not match expected type");
}

#[test]
fn interpreter_reports_live_allocation_leak_on_normal_exit() {
    let span = sp();
    let function = MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals: vec![MirLocal {
            ty: Type::primitive(Primitive::String),
            name: "leaked".to_owned(),
            span: Some(span),
            mutable: false,
            is_param: false,
            is_borrowed: false,
        }],
        blocks: vec![BasicBlock {
            instructions: vec![Instruction {
                kind: InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "forever".to_owned(),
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
    };
    let module = MirModule {
        structs: Vec::new(),
        functions: vec![function],
        tests: Vec::new(),
    };
    let verified = verify_module(&module).expect("structurally valid MIR");
    let result = Interpreter::new().run_main(&verified);
    match result.outcome {
        ExecutionOutcome::InternalError(message) => {
            assert!(message.contains("memory leak"), "{message}");
            assert!(message.contains('1'), "{message}");
        }
        other => panic!("expected leak internal error, got {other:?}"),
    }
}
