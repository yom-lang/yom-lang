//! Foreign-call verification and interpreter preflight (ADR-034):
//! default/env-only verification rejects every `CallTarget::Foreign`
//! as E9000; the driver-granted operation accepts exactly the canonical
//! one-string-arg `Result[int, int]` shape; the interpreter refuses
//! the whole module before executing any instruction.

use std::collections::HashMap;

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, CallTarget, ConstValue, EnvGrants, ExecutionOutcome, ForeignGrants, Instruction,
    InstructionKind, Interpreter, LocalId, MirEnum, MirEnumField, MirFunction, MirLocal, MirModule,
    MirTest, MirVariant, Operand, ParamMode, Terminator, TerminatorKind, verify_module,
    verify_module_with_env, verify_module_with_grants,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Layout, Primitive, Type};

const RESULT_SYM: usize = 77;

fn span(start: usize, end: usize) -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), start, end).expect("valid span")
}

fn sp() -> SourceSpan {
    span(0, 1)
}

fn target_id() -> yom_mir::OperationId {
    yom_mir::OperationId([1; 32])
}

fn call_span() -> SourceSpan {
    span(40, 55)
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn result_enum() -> MirEnum {
    MirEnum {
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
    }
}

fn local(ty: Type, name: &str, mutable: bool, is_param: bool) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable,
        is_param,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn instr(kind: InstructionKind, span: SourceSpan) -> Instruction {
    Instruction { kind, span }
}

/// Builds one void function: local 0 is the string input (a read
/// parameter, or a `MakeString` local for test bodies), local 1 the
/// `Result[int, int]` destination, and local 2 an initialized int.
#[allow(clippy::too_many_arguments)]
fn foreign_function(
    name: &str,
    symbol: Option<SymbolId>,
    as_test: bool,
    args: Vec<Operand>,
    dest: Option<LocalId>,
    marker_local: usize,
    target: yom_mir::OperationId,
    call_span: SourceSpan,
    print_before: bool,
) -> MirFunction {
    let mut instructions = Vec::new();
    if as_test {
        instructions.push(instr(
            InstructionKind::MakeString {
                dest: lid(0),
                value: "hi".to_owned(),
            },
            sp(),
        ));
    } else {
        instructions.push(instr(
            InstructionKind::Const {
                dest: lid(2),
                value: ConstValue::Int(1),
            },
            sp(),
        ));
    }
    if print_before {
        instructions.push(instr(
            InstructionKind::Call {
                dest: None,
                target: CallTarget::Print,
                args: vec![Operand::Local(lid(0))],
            },
            sp(),
        ));
    }
    instructions.push(instr(
        InstructionKind::Borrow {
            arg_index: 0,
            local: lid(marker_local),
        },
        sp(),
    ));
    instructions.push(instr(
        InstructionKind::Call {
            dest,
            target: CallTarget::Foreign(target),
            args,
        },
        call_span,
    ));
    instructions.push(instr(
        InstructionKind::EndBorrow {
            arg_index: 0,
            local: lid(marker_local),
        },
        sp(),
    ));
    MirFunction {
        symbol,
        name: name.to_owned(),
        params: if as_test { Vec::new() } else { vec![lid(0)] },
        locals: vec![
            local(
                Type::primitive(Primitive::String),
                "input",
                as_test,
                !as_test,
            ),
            local(
                Type::Enum(SymbolId::from_index(RESULT_SYM)),
                "result",
                true,
                false,
            ),
            local(Type::int(), "n", true, false),
        ],
        blocks: vec![BasicBlock {
            instructions,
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
    }
}

fn module_of(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        structs: Vec::new(),
        enums: vec![result_enum()],
        functions,
        tests: Vec::new(),
    }
}

fn call_module(args: Vec<Operand>, dest: Option<LocalId>, marker_local: usize) -> MirModule {
    module_of(vec![foreign_function(
        "main",
        Some(SymbolId::from_index(0)),
        false,
        args,
        dest,
        marker_local,
        target_id(),
        call_span(),
        false,
    )])
}

fn valid_call_module() -> MirModule {
    call_module(vec![Operand::Local(lid(0))], Some(lid(1)), 0)
}

/// The trusted expected destination for `success`: the fixed
/// canonical symbol 77, stated independently of any module under
/// test (never read back from a destination local or enum).
fn trusted_result_symbols(success: Primitive) -> HashMap<Primitive, SymbolId> {
    HashMap::from([(success, SymbolId::from_index(RESULT_SYM))])
}

fn expect_foreign_destination_at_call_span(diagnostics: &[yom_diagnostics::Diagnostic]) {
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.span == Some(call_span())
                && diagnostic.message.contains("foreign call destination")
        }),
        "expected foreign call destination rejection at call span, got {diagnostics:?}"
    );
}

#[test]
#[ignore = "manual release-mode measurement, no wall-clock assertions"]
fn verifier_scaling() {
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    for count in [100, 1000, 10000] {
        let mut module = valid_call_module();
        let instructions = &mut module.functions[0].blocks[0].instructions;
        let call = instructions[1..].to_vec();
        for _ in 1..count {
            instructions.extend_from_slice(&call);
        }
        let verify = || verify_module_with_grants(&module, None, &grants).unwrap();
        drop(verify());
        let mut samples = [0; 9];
        for sample in &mut samples {
            let start = std::time::Instant::now();
            let verified = verify();
            *sample = start.elapsed().as_nanos();
            drop(std::hint::black_box(verified));
        }
        samples.sort_unstable();
        println!("{count} calls: median {} ns", samples[4]);
    }
}

fn expect_e9000(diagnostics: &[yom_diagnostics::Diagnostic], needle: &str) {
    assert!(
        !diagnostics.is_empty(),
        "expected rejection containing {needle:?}"
    );
    for diagnostic in diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected a diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn default_and_env_only_verification_reject_foreign() {
    let module = valid_call_module();
    let diagnostics = verify_module(&module).expect_err("default verification must reject");
    expect_e9000(&diagnostics, "foreign");

    let env = EnvGrants {
        wrappers: HashMap::new(),
        enums: HashMap::new(),
    };
    let diagnostics =
        verify_module_with_env(&module, &env).expect_err("env-only verification must reject");
    expect_e9000(&diagnostics, "foreign");
}

#[test]
fn owned_grants_require_the_declared_noncopy_payload() {
    use yom_mir::ForeignSignature;
    for output in [Primitive::String, Primitive::Buffer] {
        let params = [Primitive::Buffer, Primitive::Int];
        assert!(ForeignSignature::signed(&params).is_none());
        for capacity in [0, 16_777_217] {
            assert!(ForeignSignature::owned(&params, output, capacity).is_none());
        }
        let signature = ForeignSignature::owned(&params, output, 4).unwrap();
        let grants = ForeignGrants::typed([(target_id(), signature)])
            .with_result_symbols(trusted_result_symbols(output));
        let mut module = call_module(
            vec![Operand::Local(lid(0)), Operand::Local(lid(2))],
            Some(lid(1)),
            0,
        );
        module.functions[0].locals[0].ty = Type::primitive(Primitive::Buffer);
        module.enums[0].copyable = false;
        module.enums[0].variants[0].payload[0].ty = Type::primitive(output);
        let verify = |m: &MirModule| verify_module_with_grants(m, None, &grants);
        assert_eq!(
            verify(&module).unwrap().foreign_signature(target_id()),
            Some(signature)
        );
        expect_e9000(&verify_module(&module).unwrap_err(), "ungranted");
        let mut bad = module.clone();
        bad.functions[0].blocks[0].instructions.remove(0);
        assert!(verify(&bad).is_err());
        for defect in 0..5 {
            let mut bad = module.clone();
            let info = &mut bad.enums[0];
            match defect {
                0 => info.copyable = true,
                1 => info.variants[0].payload[0].ty = Type::int(),
                2 => info.variants[1].payload[0].ty = Type::primitive(output),
                3 => info.variants[0].discriminant = 2,
                _ => info.variants[0].payload[0].offset = 0,
            }
            expect_e9000(&verify(&bad).unwrap_err(), "foreign call destination");
        }
        let wrong = ForeignSignature::owned(&params[..1], output, 4).unwrap();
        let grants = ForeignGrants::typed([(target_id(), wrong)])
            .with_result_symbols(trusted_result_symbols(output));
        expect_e9000(
            &verify_module_with_grants(&module, None, &grants).unwrap_err(),
            "foreign call expects",
        );
    }
}

#[test]
fn typed_grant_checks_later_operands_markers_and_layout() {
    use yom_mir::ForeignSignature;
    let signature = ForeignSignature::signed(&[Primitive::String, Primitive::Int]).unwrap();
    let grants = ForeignGrants::typed([(target_id(), signature)])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let module = call_module(
        vec![Operand::Local(lid(0)), Operand::Local(lid(2))],
        Some(lid(1)),
        0,
    );
    let verify = |m: &MirModule| verify_module_with_grants(m, None, &grants);
    assert_eq!(
        verify(&module).unwrap().foreign_signature(target_id()),
        Some(signature)
    );
    let mut bad = module.clone();
    bad.functions[0].blocks[0].instructions.remove(0);
    assert!(verify(&bad).is_err());
    let mut bad = module.clone();
    bad.functions[0].blocks[0].instructions.remove(1);
    expect_e9000(&verify(&bad).unwrap_err(), "missing borrow");
    let mut bad = module.clone();
    bad.enums[0].variants[1].payload[0].offset = 0;
    expect_e9000(&verify(&bad).unwrap_err(), "foreign call destination");
    let bad = call_module(
        vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
        Some(lid(1)),
        0,
    );
    expect_e9000(&verify(&bad).unwrap_err(), "foreign call argument");
}

#[test]
fn multiple_string_borrows_end_in_reverse_order_after_a_scalar_call() {
    use yom_mir::ForeignSignature;
    let scalar = yom_mir::OperationId([3; 32]);
    let grants = ForeignGrants::typed([
        (scalar, ForeignSignature::signed(&[Primitive::Int]).unwrap()),
        (
            target_id(),
            ForeignSignature::signed(&[Primitive::String; 2]).unwrap(),
        ),
    ])
    .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let mut module = call_module(vec![Operand::Local(lid(0)); 2], Some(lid(1)), 0);
    let body = &mut module.functions[0].blocks[0].instructions;
    body.insert(
        1,
        instr(
            InstructionKind::Call {
                dest: Some(lid(1)),
                target: CallTarget::Foreign(scalar),
                args: vec![Operand::Local(lid(2))],
            },
            sp(),
        ),
    );
    body.insert(
        3,
        instr(
            InstructionKind::Borrow {
                arg_index: 1,
                local: lid(0),
            },
            sp(),
        ),
    );
    body.insert(
        5,
        instr(
            InstructionKind::EndBorrow {
                arg_index: 1,
                local: lid(0),
            },
            sp(),
        ),
    );
    let verify = |m: &MirModule| verify_module_with_grants(m, None, &grants);
    verify(&module).expect("distinct read positions may borrow the same local");
    // Foreign parameters are read-only. Structural marker validation
    // must reject this forged exclusive access even before alias analysis.
    let mut exclusive = module.clone();
    exclusive.functions[0].blocks[0].instructions[3].kind = InstructionKind::BorrowMut {
        arg_index: 1,
        local: lid(0),
    };
    expect_e9000(
        &verify(&exclusive).unwrap_err(),
        "borrow markers before call do not match the callee signature",
    );
    module.functions[0].blocks[0].instructions.swap(5, 6);
    expect_e9000(&verify(&module).unwrap_err(), "EndBorrow markers");
}

#[test]
fn signed_grant_identity_and_arity_are_independent() {
    use yom_mir::ForeignSignature;

    let module = valid_call_module();
    let verify = |key, signature| {
        let grants = ForeignGrants::typed([(key, signature)])
            .with_result_symbols(trusted_result_symbols(Primitive::Int));
        verify_module_with_grants(&module, None, &grants)
    };
    let signed = ForeignSignature::signed(&[Primitive::String]).unwrap();
    let verified = verify(target_id(), signed).unwrap();
    assert_eq!(verified.foreign_signature(target_id()), Some(signed));

    expect_e9000(
        &verify(yom_mir::OperationId([2; 32]), signed).unwrap_err(),
        "ungranted foreign",
    );
    let wrong = ForeignSignature::signed(&[Primitive::String, Primitive::Int]).unwrap();
    expect_e9000(
        &verify(target_id(), wrong).unwrap_err(),
        "foreign call expects",
    );
}

#[test]
fn g1_identity_foreign_read_cannot_overlap_exclusive_loan() {
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let mut module = valid_call_module();
    let function = &mut module.functions[0];
    function.locals[0].mutable = true;
    function.locals[0].param_mode = ParamMode::Mut;
    // The exclusive parameter may be reborrowed for a read, not while
    // another exclusive marker on that same root spans the foreign call.
    verify_module_with_grants(&module, None, &grants).unwrap();
    let instructions = &mut module.functions[0].blocks[0].instructions;
    instructions.insert(
        1,
        instr(
            InstructionKind::BorrowMut {
                arg_index: 0,
                local: lid(0),
            },
            sp(),
        ),
    );
    instructions.push(instr(
        InstructionKind::EndBorrow {
            arg_index: 0,
            local: lid(0),
        },
        sp(),
    ));
    let errors = verify_module_with_grants(&module, None, &grants).unwrap_err();
    expect_e9000(&errors, "borrow markers before call do not match");
}

#[test]
fn granted_exact_operation_accepts_canonical_call() {
    let module = valid_call_module();
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let verified = verify_module_with_grants(&module, None, &grants)
        .expect("granted canonical foreign call verifies");
    assert_eq!(verified.module().functions.len(), 1);

    // The same call under a different (forged) operation is ungranted.
    let forged = ForeignGrants::new([yom_mir::OperationId([2; 32])])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let diagnostics = verify_module_with_grants(&module, None, &forged)
        .expect_err("forged operation must reject");
    expect_e9000(&diagnostics, "ungranted foreign");
}

#[test]
fn foreign_result_identity_rejects_equal_layout_substitution() {
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let mut module = valid_call_module();
    let mut impostor = result_enum();
    impostor.symbol = SymbolId::from_index(78);
    module.enums.push(impostor);
    verify_module_with_grants(&module, None, &grants)
        .expect("original Result[int, int] destination must verify");

    module.functions[0].locals[1].ty = Type::Enum(SymbolId::from_index(78));
    let diagnostics = verify_module_with_grants(&module, None, &grants)
        .expect_err("equal-layout Result impostor must reject");
    expect_e9000(&diagnostics, "foreign call destination");
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.span == Some(call_span())
                && diagnostic.message.contains("foreign call destination")
        }),
        "expected foreign call destination rejection at call span, got {diagnostics:?}"
    );
}

#[test]
fn foreign_result_missing_or_wrong_trusted_binding_rejects() {
    use yom_mir::ForeignSignature;

    let module = valid_call_module();
    let bound = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    assert_eq!(
        verify_module_with_grants(&module, None, &bound)
            .unwrap()
            .foreign_signature(target_id()),
        Some(ForeignSignature::LegacyCount)
    );

    let signed = ForeignSignature::signed(&[Primitive::String]).unwrap();
    let wrong_symbol = SymbolId::from_index(78);
    for grants in [
        // Legacy grant with no trusted result binding at all.
        ForeignGrants::new([target_id()]),
        // Typed grant with no trusted result binding at all.
        ForeignGrants::typed([(target_id(), signed)]),
        // Bound, but to the wrong symbol for `Result[int, int]`.
        ForeignGrants::typed([(target_id(), signed)])
            .with_result_symbols(HashMap::from([(Primitive::Int, wrong_symbol)])),
        ForeignGrants::new([target_id()])
            .with_result_symbols(HashMap::from([(Primitive::Int, wrong_symbol)])),
    ] {
        let diagnostics = verify_module_with_grants(&module, None, &grants)
            .expect_err("missing or wrong trusted result binding must reject");
        expect_e9000(&diagnostics, "foreign call destination");
        expect_foreign_destination_at_call_span(&diagnostics);
    }
}

#[test]
fn foreign_result_identity_rejects_signed_and_owned_equal_layout_substitutions() {
    use yom_mir::ForeignSignature;

    // Signed `[String]`: identical `Result[int, int]` clone 78 is an
    // impostor for the trusted symbol 77, exactly as for LegacyCount.
    let signed = ForeignSignature::signed(&[Primitive::String]).unwrap();
    let mut module = valid_call_module();
    let mut impostor = result_enum();
    impostor.symbol = SymbolId::from_index(78);
    module.enums.push(impostor);
    let grants = ForeignGrants::typed([(target_id(), signed)])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    assert_eq!(
        verify_module_with_grants(&module, None, &grants)
            .unwrap()
            .foreign_signature(target_id()),
        Some(signed)
    );
    module.functions[0].locals[1].ty = Type::Enum(SymbolId::from_index(78));
    let diagnostics = verify_module_with_grants(&module, None, &grants)
        .expect_err("signed equal-layout impostor must reject");
    expect_e9000(&diagnostics, "foreign call destination");
    expect_foreign_destination_at_call_span(&diagnostics);

    // Owned `[Buffer, Int] -> String | Buffer`: the same substitution
    // under the non-Copy owned payload, plus the unbound-grant reject.
    for output in [Primitive::String, Primitive::Buffer] {
        let params = [Primitive::Buffer, Primitive::Int];
        let signature = ForeignSignature::owned(&params, output, 4).unwrap();
        let mut module = call_module(
            vec![Operand::Local(lid(0)), Operand::Local(lid(2))],
            Some(lid(1)),
            0,
        );
        module.functions[0].locals[0].ty = Type::primitive(Primitive::Buffer);
        module.enums[0].copyable = false;
        module.enums[0].variants[0].payload[0].ty = Type::primitive(output);
        let mut impostor = module.enums[0].clone();
        impostor.symbol = SymbolId::from_index(78);
        module.enums.push(impostor);
        let grants = ForeignGrants::typed([(target_id(), signature)])
            .with_result_symbols(trusted_result_symbols(output));
        assert_eq!(
            verify_module_with_grants(&module, None, &grants)
                .unwrap()
                .foreign_signature(target_id()),
            Some(signature)
        );

        let unbound = ForeignGrants::typed([(target_id(), signature)]);
        let diagnostics = verify_module_with_grants(&module, None, &unbound)
            .expect_err("owned call without a trusted result binding must reject");
        expect_e9000(&diagnostics, "foreign call destination");
        expect_foreign_destination_at_call_span(&diagnostics);

        module.functions[0].locals[1].ty = Type::Enum(SymbolId::from_index(78));
        let diagnostics = verify_module_with_grants(&module, None, &grants)
            .expect_err("owned equal-layout impostor must reject");
        expect_e9000(&diagnostics, "foreign call destination");
        expect_foreign_destination_at_call_span(&diagnostics);
    }
}

#[test]
fn granted_span_still_rejects_bad_arity_type_and_destination() {
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));

    let arity = call_module(
        vec![Operand::Local(lid(0)), Operand::Local(lid(0))],
        Some(lid(1)),
        0,
    );
    let diagnostics =
        verify_module_with_grants(&arity, None, &grants).expect_err("arity must reject");
    expect_e9000(&diagnostics, "foreign call expects 1 argument");

    let wrong_type = call_module(vec![Operand::Local(lid(2))], Some(lid(1)), 2);
    let diagnostics =
        verify_module_with_grants(&wrong_type, None, &grants).expect_err("type must reject");
    expect_e9000(&diagnostics, "foreign call argument");

    let wrong_dest = call_module(vec![Operand::Local(lid(0))], Some(lid(2)), 0);
    let diagnostics =
        verify_module_with_grants(&wrong_dest, None, &grants).expect_err("dest must reject");
    expect_e9000(&diagnostics, "foreign call destination");

    let no_dest = call_module(vec![Operand::Local(lid(0))], None, 0);
    let diagnostics =
        verify_module_with_grants(&no_dest, None, &grants).expect_err("no dest must reject");
    expect_e9000(&diagnostics, "foreign call destination");
}

#[test]
fn interpreter_preflight_returns_unsupported_before_any_output() {
    assert_eq!(DiagnosticCode::UNSUPPORTED_EXECUTION.as_str(), "E0003");
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));
    let function = foreign_function(
        "main",
        Some(SymbolId::from_index(0)),
        false,
        vec![Operand::Local(lid(0))],
        Some(lid(1)),
        0,
        target_id(),
        call_span(),
        true,
    );
    let module = module_of(vec![function]);
    let verified = verify_module_with_grants(&module, None, &grants).expect("granted verifies");

    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "");
    assert_eq!(result.stderr, "");
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Unsupported {
            code: DiagnosticCode::UNSUPPORTED_EXECUTION,
            message: "native foreign calls are not supported by the interpreter".to_owned(),
            span: Some(call_span()),
        }
    );
    let ExecutionOutcome::Unsupported { code, .. } = result.outcome else {
        panic!("expected Unsupported outcome");
    };
    assert_eq!(code, DiagnosticCode::UNSUPPORTED_EXECUTION);
    assert_eq!(code.as_str(), "E0003");
}

#[test]
fn interpreter_preflight_covers_tests_and_reports_first_span() {
    let grants = ForeignGrants::new([target_id()])
        .with_result_symbols(trusted_result_symbols(Primitive::Int));

    // A test body starting with output still produces none.
    let test_function = foreign_function(
        "foreign_test",
        None,
        true,
        vec![Operand::Local(lid(0))],
        Some(lid(1)),
        0,
        target_id(),
        call_span(),
        true,
    );
    let test_module = MirModule {
        structs: Vec::new(),
        enums: vec![result_enum()],
        functions: Vec::new(),
        tests: vec![MirTest {
            name: "foreign".to_owned(),
            span: sp(),
            function: test_function,
        }],
    };
    let verified =
        verify_module_with_grants(&test_module, None, &grants).expect("granted test verifies");
    let result = Interpreter::new().run_test(&verified, 0);
    assert_eq!(result.stdout, "");
    assert_eq!(result.stderr, "");
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Unsupported {
            code: DiagnosticCode::UNSUPPORTED_EXECUTION,
            message: "native foreign calls are not supported by the interpreter".to_owned(),
            span: Some(call_span()),
        }
    );
    let ExecutionOutcome::Unsupported { code, .. } = result.outcome else {
        panic!("expected Unsupported outcome");
    };
    assert_eq!(code, DiagnosticCode::UNSUPPORTED_EXECUTION);
    assert_eq!(code.as_str(), "E0003");

    // Module order: a helper defined before `main` reports its
    // call span first, even though `main` is the entry point.
    let first = span(100, 110);
    let second = span(200, 210);
    let helper = foreign_function(
        "helper",
        Some(SymbolId::from_index(1)),
        false,
        vec![Operand::Local(lid(0))],
        Some(lid(1)),
        0,
        target_id(),
        first,
        false,
    );
    let main = foreign_function(
        "main",
        Some(SymbolId::from_index(0)),
        false,
        vec![Operand::Local(lid(0))],
        Some(lid(1)),
        0,
        target_id(),
        second,
        false,
    );
    let module = module_of(vec![helper, main]);
    let verified = verify_module_with_grants(&module, None, &grants).expect("granted verifies");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Unsupported {
            code: DiagnosticCode::UNSUPPORTED_EXECUTION,
            message: "native foreign calls are not supported by the interpreter".to_owned(),
            span: Some(first),
        }
    );
}

#[test]
fn f08_conflicting_operations_never_grant_linkage() {
    use yom_mir::ForeignSignature;
    let id = target_id();
    let signature = ForeignSignature::signed(&[Primitive::String]).unwrap();
    let first = (id, signature, "yni_a_v1_first".to_owned());
    for conflict in [
        (id, signature, "yni_a_v1_second".to_owned()),
        (id, ForeignSignature::LegacyCount, first.2.clone()),
        (yom_mir::OperationId([2; 32]), signature, first.2.clone()),
    ] {
        let grants = ForeignGrants::operations([first.clone(), conflict, first.clone()])
            .with_result_symbols(trusted_result_symbols(Primitive::Int));
        assert!(!grants.allows(id));
        let errors = verify_module_with_grants(&valid_call_module(), None, &grants).unwrap_err();
        expect_e9000(&errors, "conflicting foreign operation plans");
    }
}

#[test]
fn f08_equal_shape_grants_cannot_swap_call_sites() {
    use yom_hir::{HirExprKind, HirStmtKind};
    use yom_mir::{
        AggregateFacts, CollectionFacts, ForeignSignature, SignatureFacts, SignatureRow,
    };
    let source = concat!(
        "fn prototype(x: int) -> Result[int, int]:\n",
        "    return Result.Ok(x)\n",
        "fn relay(x: int) -> Result[int, int]:\n",
        "    return prototype(x)\n",
    );
    let file = yom_source::SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let parsed = yom_parser::parse(&yom_lexer::lex(&file).tokens);
    let resolved = yom_resolve::resolve_module(&parsed.module);
    let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let mut hir =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    let HirStmtKind::Return { value: Some(call) } = &mut hir.functions[1].body.statements[0].kind
    else {
        panic!("expected relay return");
    };
    let HirExprKind::Call { target, .. } = &mut call.kind else {
        panic!("expected relay call");
    };
    *target = CallTarget::Foreign(target_id());
    let mut facts = SignatureFacts::from_rows(SignatureRow::from_checked(&checked.info));
    let mut module =
        yom_mir::lower_module_with_bindings(&hir, &checked.info.binding_types(), &mut facts)
            .unwrap();
    let (result, _, _) = checked.info.result_bindings().next().unwrap();
    let other = yom_mir::OperationId([2; 32]);
    let signature = ForeignSignature::signed(&[Primitive::Int]).unwrap();
    let grants = ForeignGrants::operations([
        (target_id(), signature, "yni_a_v1_first".into()),
        (other, signature, "yni_a_v1_second".into()),
    ])
    .with_result_symbols(HashMap::from([(Primitive::Int, result)]));
    let verify = |module: &MirModule| {
        yom_mir::verify_module_with_signature_facts(
            module,
            None,
            &grants,
            &CollectionFacts::default(),
            &AggregateFacts::default(),
            &facts,
        )
    };
    verify(&module).expect("original operation");
    let mut forged = false;
    for block in &mut module.functions[1].blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::Call {
                target: CallTarget::Foreign(id),
                ..
            } = &mut instruction.kind
            {
                *id = other;
                forged = true;
            }
        }
    }
    assert!(forged);
    expect_e9000(
        &verify(&module).unwrap_err(),
        "foreign operation binding mismatch",
    );
}
