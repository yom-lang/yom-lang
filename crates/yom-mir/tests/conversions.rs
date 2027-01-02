//! Conversion verifier negatives start with real checker rows and lowered MIR.

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::{
    AggregateFacts, AggregateRow, InstructionKind, LocalId, MirModule, verify_module,
    verify_module_with_aggregate_facts,
};
use yom_resolve::{ImportedModule, ModuleExport, ModuleExportKind, SymbolId};
use yom_source::{SourceFile, SourceId};
use yom_types::{ConversionMode, Primitive, Type, TypeInfo};

fn lower(body: &str) -> (MirModule, TypeInfo) {
    let source = format!("import std.convert\n\n{body}");
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", source);
    let parsed = yom_parser::parse(&yom_lexer::lex(&file).tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let imports = [ImportedModule {
        path: vec!["std".into(), "convert".into()],
        exports: [("to_int", 8), ("try_u8", 11)]
            .into_iter()
            .map(|(name, family)| ModuleExport {
                name: name.into(),
                symbol: SymbolId::from_index(usize::from(family)),
                span: parsed.module.span,
                kind: ModuleExportKind::IntegerConversion { family },
            })
            .collect(),
    }];
    let resolved = yom_resolve::resolve_module_with_imports(&parsed.module, &imports);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    assert!(resolved.resolution.external_functions().is_empty());
    let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mut hir =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    yom_hir::monomorphize(&mut hir).unwrap();
    (yom_mir::lower_module(&hir).unwrap(), checked.info)
}

fn rows(info: &TypeInfo) -> Vec<AggregateRow> {
    let mut rows = AggregateRow::from_results(info);
    rows.extend(AggregateRow::from_conversions(info));
    rows
}

fn errors(module: &MirModule, rows: Vec<AggregateRow>) -> Vec<Diagnostic> {
    verify_module_with_aggregate_facts(
        module,
        None,
        &Default::default(),
        &Default::default(),
        &AggregateFacts::from_rows(rows),
    )
    .err()
    .unwrap_or_default()
}

fn index(module: &MirModule) -> usize {
    module.functions[0].blocks[0]
        .instructions
        .iter()
        .position(|i| matches!(i.kind, InstructionKind::Convert { .. }))
        .unwrap()
}

fn reason(diagnostics: &[Diagnostic], block: usize, i: usize, why: &str) {
    let conversions: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.message.contains("invalid MIR: conversion "))
        .cloned()
        .collect();
    assert_eq!(
        conversions,
        [Diagnostic::error(
            DiagnosticCode::INVALID_MIR,
            format!("internal compiler error: invalid MIR: conversion 0:{block}:{i}: {why}"),
        )],
        "{diagnostics:?}"
    );
}

const CHECKED: &str =
    "fn f(n: int) -> Result[u8, ConversionError]:\n    return convert.try_u8(n)\n";

#[test]
fn convert_modes_and_missing_facts() {
    let (mut total, _) = lower("fn f(b: u8) -> int:\n    return convert.to_int(b)\n");
    assert!(verify_module(&total).is_ok());
    let i = index(&total);
    let InstructionKind::Convert { mode, .. } =
        &mut total.functions[0].blocks[0].instructions[i].kind
    else {
        unreachable!()
    };
    *mode = ConversionMode::Checked;
    reason(&errors(&total, vec![]), 0, i, "mode");

    let (checked, info) = lower(CHECKED);
    let i = index(&checked);
    assert!(errors(&checked, rows(&info)).is_empty());
    reason(
        &verify_module(&checked).err().unwrap(),
        0,
        i,
        "missing error identity",
    );
    reason(
        &errors(&checked, AggregateRow::from_results(&info)),
        0,
        i,
        "missing error identity",
    );
    reason(
        &errors(&checked, AggregateRow::from_conversions(&info)),
        0,
        i,
        "missing result identity",
    );
    for why in [
        "invalid local",
        "noninteger pair",
        "source type",
        "mode",
        "destination type",
    ] {
        let mut module = checked.clone();
        let f = &mut module.functions[0];
        let InstructionKind::Convert {
            operand,
            dest,
            source,
            mode,
            ..
        } = &mut f.blocks[0].instructions[i].kind
        else {
            unreachable!()
        };
        match why {
            "invalid local" => *operand = *dest,
            "noninteger pair" => *source = Primitive::Bool,
            "source type" => *source = Primitive::I64,
            "mode" => *mode = ConversionMode::Total,
            _ => f.locals[dest.index()].ty = Type::int(),
        }
        reason(&errors(&module, rows(&info)), 0, i, why);
    }
    let mut dead = checked.functions[0].blocks[0].clone();
    let InstructionKind::Convert { operand, .. } = &mut dead.instructions[i].kind else {
        unreachable!()
    };
    *operand = LocalId::from_index(999);
    let mut module = checked;
    let block = module.functions[0].blocks.len();
    module.functions[0].blocks.push(dead);
    reason(&errors(&module, rows(&info)), block, i, "invalid local");
}

#[test]
fn f04_float_dead_block_and_error_identity() {
    let (original, info) = lower(&format!(
        "fn g(x: float) -> Result[u8, FloatConversionError]:\n    return convert.try_u8(x)\n\n{CHECKED}"
    ));
    assert!(errors(&original, rows(&info)).is_empty());
    let i = index(&original);
    let integer_result = original.functions[1].return_type;
    for why in [
        "mode",
        "source type",
        "destination type",
        "missing result identity",
    ] {
        let mut module = original.clone();
        let f = &mut module.functions[0];
        let block = f.blocks.len();
        let mut dead = f.blocks[0].clone();
        let InstructionKind::Convert {
            source,
            destination,
            mode,
            dest,
            ..
        } = &mut dead.instructions[i].kind
        else {
            unreachable!()
        };
        match why {
            "mode" => *mode = ConversionMode::Total,
            "source type" => *source = Primitive::F64,
            "destination type" => {
                let mut local = f.locals[dest.index()].clone();
                local.ty = integer_result;
                *dest = LocalId::from_index(f.locals.len());
                f.locals.push(local);
            }
            _ => *destination = Primitive::U16,
        }
        f.blocks.push(dead);
        reason(&errors(&module, rows(&info)), block, i, why);
    }
    let mut forged = original;
    let error = forged
        .enums
        .iter_mut()
        .find(|e| e.name == "FloatConversionError")
        .unwrap();
    error.variants.swap(0, 2);
    assert!(
        errors(&forged, rows(&info))
            .iter()
            .any(|d| d.message.contains("aggregate identity mismatch"))
    );
}

#[test]
fn convert_nominal_and_shell_identity() {
    let (original, info) = lower(&format!(
        "{CHECKED}\nenum RangeProblem:\n    OutOfRange\n\nfn other() -> Result[u8, RangeProblem]:\n    return Result.Err(RangeProblem.OutOfRange)\n"
    ));
    let i = index(&original);
    let incorrect = original.functions[1].return_type;
    let mut forged = original.clone();
    let InstructionKind::Convert { dest, .. } = &forged.functions[0].blocks[0].instructions[i].kind
    else {
        unreachable!()
    };
    let dest = dest.index();
    forged.functions[0].locals[dest].ty = incorrect;
    reason(&errors(&forged, rows(&info)), 0, i, "destination type");
    for name in ["ConversionError", "Result[u8, ConversionError]"] {
        let mut forged = original.clone();
        let e = forged.enums.iter_mut().find(|e| e.name == name).unwrap();
        e.variants[0].discriminant = 9;
        let diagnostics = errors(&forged, rows(&info));
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("aggregate identity mismatch"))
        );
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.message.contains("invalid MIR: conversion "))
        );
    }
}

#[test]
fn convert_conflicts_are_sticky() {
    let (module, info) = lower(CHECKED);
    let trusted = rows(&info);
    assert!(errors(&module, [trusted.clone(), trusted.clone()].concat()).is_empty());
    let result = info.result_bindings().next().unwrap().0;
    for (index, symbol) in [(0, 900), (1, 901), (1, result.index())] {
        let mut changed = trusted[index].clone();
        changed.remap(&|_| SymbolId::from_index(symbol), &|_| {});
        for reverse in [false, true] {
            let mut conflict = trusted.clone();
            conflict.push(changed.clone());
            if reverse {
                conflict.reverse();
            }
            conflict.extend(trusted.clone());
            assert_eq!(
                errors(&module, conflict),
                [Diagnostic::error(
                    DiagnosticCode::INVALID_MIR,
                    "conflicting aggregate identity facts",
                )]
            );
        }
    }
}
