//! Freeze the checked graph and lowering, then independently attack the
//! supplied grants and candidate, including unreachable sites.
use std::sync::Arc;
use yom_diagnostics::DiagnosticCode;
use yom_hir::{HirExprKind, HirStmtKind};
use yom_mir::{
    AggregateFacts, CallTarget, CollectionFacts, ForeignGrants, ForeignSignature, FrameNode,
    FrameResult, InstructionKind, MirModule, OperationId, SignatureFacts, SignatureRow,
    verify_module_with_signature_facts,
};
use yom_source::{SourceFile, SourceId};
use yom_types::{Primitive, Type};

#[test]
fn f09_verified_tree_and_cleanup() {
    let file = SourceFile::new(
        SourceId::from_index(0),
        "tree.yom",
        r#"enum Kind:
    Transport
    Protocol
    Domain
struct Failure:
    kind: Kind
    code: i32
    detail: Option[buffer]
struct Pair:
    x: u32
    y: u32
    text: Option[string]
struct Other:
    x: u32
    y: u32
    text: Option[string]
fn prototype() -> Result[Pair, Failure]:
    return Result.Ok(Pair { x: 1, y: 2, text: Option.None })
fn relay() -> Result[Pair, Failure]:
    return prototype()
fn unused() -> Result[Other, Failure]:
    return Result.Ok(Other { x: 1, y: 2, text: Option.None })
"#,
    );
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
    let id = OperationId([9; 32]);
    *target = CallTarget::Foreign(id);
    let structure = |name| info.struct_by_name(name).unwrap().symbol;
    let option = |p| {
        info.option_bindings()
            .find(|(_, ty)| *ty == Type::Primitive(p))
            .unwrap()
            .0
    };
    let result = |name| {
        info.result_bindings()
            .find(|(_, ty, _)| *ty == Type::Struct(structure(name)))
            .unwrap()
            .0
    };
    let graph = FrameResult {
        result: result("Pair"),
        failure: structure("Failure"),
        kind: info.enum_by_name("Kind").unwrap().symbol,
        detail: option(Primitive::Buffer),
    };
    let tree = |name, symbol, offset, capacity| {
        Arc::new(FrameNode::Record(
            structure(name),
            vec![
                ("x".into(), FrameNode::Leaf(Primitive::U32, 16, 0)),
                ("y".into(), FrameNode::Leaf(Primitive::U32, 24, 0)),
                (
                    "text".into(),
                    FrameNode::Optional(
                        symbol,
                        32,
                        Box::new(FrameNode::Leaf(Primitive::String, offset, capacity)),
                    ),
                ),
            ],
        ))
    };
    let text = option(Primitive::String);
    let signature = ForeignSignature::structured(&[], 0).unwrap();
    let base = ForeignGrants::operations([(id, signature, "yni4_a_v1_pair".to_owned())])
        .with_target("x86_64-unknown-linux-gnu");
    let make = |graph, node| {
        base.clone()
            .with_frames([(id, graph)])
            .with_trees([(id, node)])
    };
    let grants = make(graph, tree("Pair", text, 40, 4));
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
    verify(&module, &grants).expect("checked structured call");
    let reject = |module: &MirModule, grants: &ForeignGrants| {
        let errors = verify(module, grants).unwrap_err();
        assert!(!errors.is_empty() && errors.iter().all(|e| e.code == DiagnosticCode::INVALID_MIR));
    };
    reject(&module, &ForeignGrants::default());
    reject(&module, &base.clone().with_frames([(id, graph)]));
    for node in [
        tree("Pair", text, 32, 4),
        tree("Pair", text, 40, 5),
        tree("Other", text, 40, 4),
        tree("Pair", graph.detail, 40, 4),
    ] {
        reject(&module, &make(graph, node));
    }
    reject(
        &module,
        &make(
            FrameResult {
                result: result("Other"),
                ..graph
            },
            tree("Pair", text, 40, 4),
        ),
    );
    reject(
        &module,
        &grants.clone().with_trees([(id, tree("Pair", text, 40, 3))]),
    );
    let mut forged = module.clone();
    forged
        .structs
        .iter_mut()
        .find(|s| s.symbol == structure("Pair"))
        .unwrap()
        .fields
        .swap(0, 1);
    reject(&forged, &grants);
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
    reject(&forged, &grants);
    // Keep the call, destination and operation intact but retire the owner
    // before its normal return transfer and scoped scratch release.
    let mut premature = module.clone();
    for block in &mut premature.functions[1].blocks {
        if let Some((index, local)) =
            block
                .instructions
                .iter()
                .enumerate()
                .find_map(|(i, ins)| match &ins.kind {
                    InstructionKind::Call {
                        target: CallTarget::Foreign(_),
                        dest: Some(dest),
                        ..
                    } => Some((i, *dest)),
                    _ => None,
                })
        {
            let mut drop = block.instructions[index].clone();
            drop.kind = InstructionKind::Drop { local };
            block.instructions.insert(index + 1, drop);
        }
    }
    reject(&premature, &grants);
    let mut forged = module.clone();
    for instruction in forged.functions[1]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
    {
        if let InstructionKind::Call { dest, .. } = &mut instruction.kind {
            *dest = None;
        }
    }
    reject(&forged, &grants);
}
