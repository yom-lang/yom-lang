//! Bind the trusted declaration and the HIR site, then mutate only MIR or the
//! supplied grant. None of the expected symbols are read from candidate MIR.
use yom_diagnostics::DiagnosticCode;
use yom_hir::{HirExprKind, HirStmtKind};
use yom_mir::{
    AggregateFacts, CallTarget, CollectionFacts, ForeignGrants, ForeignSignature, FrameResult,
    InstructionKind, MirModule, OperationId, SignatureFacts, SignatureRow, verify_module,
    verify_module_with_signature_facts,
};
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, Type};

#[test]
fn f08_frame_signatures_are_bounded_and_do_not_widen_legacy() {
    use Primitive::*;
    assert!(ForeignSignature::frame(&[I32; 31], Void, 65_536).is_some());
    assert!(ForeignSignature::frame(&[I32; 32], Void, 0).is_none());
    assert!(ForeignSignature::frame(&[Buffer; 16], Void, 0).is_none());
    assert!(ForeignSignature::frame(&[], Bool, 65_537).is_none());
    assert!(ForeignSignature::signed(&[Int; 5]).is_none());
    for ty in [Int, Usize, Float, Void] {
        assert!(ForeignSignature::frame(&[ty], Bool, 0).is_none());
    }
    for ty in [Int, Usize, Float, Buffer, String] {
        assert!(ForeignSignature::frame(&[], ty, 0).is_none());
    }
}

#[test]
fn f08_frame_verification_rejects_substituted_plan_and_unreachable_calls() {
    let source = r#"enum Kind:
    Transport
    Protocol
    Domain
struct Failure:
    kind: Kind
    code: i32
    detail: Option[buffer]
struct Other:
    kind: Kind
    code: i32
    detail: Option[buffer]
fn prototype() -> Result[i32, Failure]:
    return Result.Ok(1)
fn relay() -> Result[i32, Failure]:
    return prototype()
fn unused() -> Result[i32, Other]:
    return Result.Ok(1)
"#;
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let parsed = yom_parser::parse(&yom_lexer::lex(&file).tokens);
    let resolved = yom_resolve::resolve_module(&parsed.module);
    let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let info = &checked.info;
    let mut hir = yom_hir::lower_module(&parsed.module, &resolved.resolution, info).unwrap();
    let HirStmtKind::Return { value: Some(call) } = &mut hir.functions[1].body.statements[0].kind
    else {
        panic!()
    };
    let HirExprKind::Call { target, .. } = &mut call.kind else {
        panic!()
    };
    let id = OperationId([1; 32]);
    *target = CallTarget::Foreign(id);
    let graph = |name| {
        let failure = info.struct_by_name(name).unwrap().symbol;
        let (result, _, _) = info
            .result_bindings()
            .find(|(_, _, err)| *err == Type::Struct(failure))
            .unwrap();
        FrameResult {
            failure,
            result,
            kind: info.enum_by_name("Kind").unwrap().symbol,
            detail: info.option_bindings().next().unwrap().0,
        }
    };
    let signature = ForeignSignature::frame(&[], Primitive::I32, 2).unwrap();
    let make = |graph, signature, name: &str| {
        ForeignGrants::operations([(id, signature, name.to_owned())])
            .with_target("x86_64-unknown-linux-gnu")
            .with_frames([(id, graph)])
    };
    let grants = make(graph("Failure"), signature, "yni4_a_v1_version");
    let mut facts = SignatureFacts::from_rows(SignatureRow::from_checked(info));
    facts.bind_operations(grants.clone());
    let module =
        yom_mir::lower_module_with_bindings(&hir, &info.binding_types(), &mut facts).unwrap();
    let verify = |module: &MirModule, grants: &ForeignGrants| {
        verify_module_with_signature_facts(
            module,
            None,
            grants,
            &CollectionFacts::default(),
            &AggregateFacts::from_checked(info),
            &facts,
        )
    };
    verify(&module, &grants).expect("original frame call");
    assert!(verify_module(&module).is_err());
    let invalid = |module: &MirModule, grants: &ForeignGrants| {
        let errors = verify(module, grants).unwrap_err();
        assert!(!errors.is_empty() && errors.iter().all(|e| e.code == DiagnosticCode::INVALID_MIR));
    };
    invalid(
        &module,
        &make(graph("Other"), signature, "yni4_a_v1_version"),
    );
    invalid(
        &module,
        &make(graph("Failure"), signature, "yni4_b_v1_version"),
    );
    invalid(
        &module,
        &make(
            graph("Failure"),
            ForeignSignature::frame(&[], Primitive::I32, 3).unwrap(),
            "yni4_a_v1_version",
        ),
    );
    invalid(
        &module,
        &grants.clone().with_target("x86_64-pc-windows-msvc"),
    );
    let mut forged = module.clone();
    let relay = &mut forged.functions[1];
    let block = relay
        .blocks
        .iter()
        .find(|b| {
            b.instructions.iter().any(|i| {
                matches!(
                    i.kind,
                    InstructionKind::Call {
                        target: CallTarget::Foreign(_),
                        ..
                    }
                )
            })
        })
        .unwrap()
        .clone();
    relay.blocks.push(block);
    invalid(&forged, &grants);
    let mut forged = module.clone();
    let result = graph("Failure").result;
    let other = graph("Other").result;
    for local in &mut forged.functions[1].locals {
        if local.ty == Type::Enum(result) {
            local.ty = Type::Enum(other);
        }
    }
    invalid(&forged, &grants);
    let mut forged = module.clone();
    forged
        .structs
        .iter_mut()
        .find(|s| s.symbol == graph("Failure").failure)
        .unwrap()
        .fields[2]
        .offset = 8;
    invalid(&forged, &grants);
}
