//! Native nominal declarations participate in the ordinary G1 registry. Only
//! function placeholders remain external; all type IDs are importer-local.
use super::*;
use crate::native::structured::Output;
use std::sync::Arc;
use yom_mir::FrameNode;

pub(super) fn declarations(module: &PreparedModule) -> Option<crate::program::ProjectInput<'_>> {
    let PreparedBody::Native(package) = &module.body else {
        return None;
    };
    let types = package.declarations.as_ref()?;
    Some(crate::program::ProjectInput {
        path: module.loaded.path.clone(),
        owner: Some(&module.loaded.identity),
        module: &types.module,
        resolution: &types.resolution,
    })
}

pub(super) fn exports(package: &crate::native::NativePackage) -> Vec<ModuleExport> {
    let mut exports: Vec<_> = package
        .exports
        .iter()
        .enumerate()
        .map(|(i, export)| ModuleExport {
            name: export.name.clone(),
            symbol: SymbolId::from_index(i),
            span: export.symbol_span,
            kind: ModuleExportKind::Function,
        })
        .collect();
    if let Some(types) = &package.declarations {
        for (name, kind) in std::iter::once((&types.module.enums[0].name, ModuleExportKind::Enum))
            .chain(
                types
                    .module
                    .structs
                    .iter()
                    .map(|s| (&s.name, ModuleExportKind::Struct)),
            )
        {
            exports.push(ModuleExport {
                name: name.name.clone(),
                // Resolver placeholder keys share one namespace with exports;
                // keep the function indices disjoint from declaration symbols.
                symbol: SymbolId::from_index(
                    package.exports.len()
                        + types
                            .resolution
                            .symbol_at(name.span)
                            .expect("resolved declaration")
                            .index(),
                ),
                span: name.span,
                kind,
            });
        }
    }
    exports
}

pub(super) fn check(
    module: &yom_parser::yom_ast::Module,
    resolution: &Resolution,
    prepared: &[PreparedModule],
    signatures: &HashMap<SymbolId, ExternalFunctionInfo>,
    materialize: &[(CanonicalType, SourceSpan)],
) -> yom_types::TypeCheckResult {
    let mut native = Vec::new();
    for external in resolution.external_functions() {
        let Some(m) = prepared
            .iter()
            .find(|m| m.loaded.path == external.module_path)
        else {
            continue;
        };
        let PreparedBody::Native(package) = &m.body else {
            continue;
        };
        let Some(types) = &package.declarations else {
            continue;
        };
        let Some(failure) = resolution.symbol_at(types.module.structs[0].name.span) else {
            return yom_types::TypeCheckResult {
                info: TypeInfo::default(),
                diagnostics: vec![internal_diagnostic(
                    "unprojected native failure declaration",
                )],
            };
        };
        let export = &package.exports[external.export_symbol.index()];
        let mut options = 0;
        let mut root = export.structured.as_deref();
        while let Some(Output::Optional(child)) = root {
            options += 1;
            root = Some(child);
        }
        let success = match root {
            None => Type::Primitive(export.signature.result()),
            Some(Output::Leaf(p, _)) => Type::Primitive(*p),
            Some(Output::Record(i, _)) => Type::Struct(
                resolution
                    .symbol_at(types.module.structs[*i].name.span)
                    .expect("projected native declarations"),
            ),
            Some(Output::Optional(_)) => unreachable!(),
        };
        native.push(yom_types::NativeFunctionInfo {
            symbol: external.symbol,
            inputs: export
                .input_names
                .iter()
                .cloned()
                .zip(export.signature.params().iter().copied())
                .collect(),
            success,
            options,
            failure,
            span: export.symbol_span,
        });
    }
    yom_types::check_module_with_native_results(
        module,
        resolution,
        signatures,
        materialize,
        &native,
    )
}

pub(super) type Binding = (
    yom_hir::OperationId,
    yom_mir::FrameResult,
    Option<Arc<FrameNode>>,
);

fn bind(
    output: &Output,
    declarations: &yom_parser::yom_ast::Module,
    resolution: &Resolution,
    info: &TypeInfo,
    cursor: &mut u32,
) -> Option<FrameNode> {
    let start = *cursor;
    Some(match output {
        Output::Leaf(p, capacity) => {
            *cursor = (start + 8 + capacity).next_multiple_of(8);
            FrameNode::Leaf(*p, start, *capacity)
        }
        Output::Optional(inner) => {
            *cursor += 8;
            let child = bind(inner, declarations, resolution, info, cursor)?;
            let (id, _) = info.option_bindings().find(|(_, ty)| *ty == child.ty())?;
            FrameNode::Optional(id, start, Box::new(child))
        }
        Output::Record(index, fields) => {
            let id = resolution.symbol_at(declarations.structs[*index].name.span)?;
            let mut bound = Vec::new();
            for (name, child) in fields {
                bound.push((
                    name.clone(),
                    bind(child, declarations, resolution, info, cursor)?,
                ));
            }
            FrameNode::Record(id, bound)
        }
    })
}

pub(super) fn frames(
    prepared: &[PreparedModule],
    resolution: &Resolution,
    info: &TypeInfo,
) -> Vec<Binding> {
    let mut bindings = Vec::new();
    let Some((detail, _)) = info
        .option_bindings()
        .find(|(_, ty)| *ty == Type::Primitive(Primitive::Buffer))
    else {
        return bindings;
    };
    for module in prepared {
        let PreparedBody::Native(package) = &module.body else {
            continue;
        };
        let Some(types) = &package.declarations else {
            continue;
        };
        let Some(kind) = resolution.symbol_at(types.module.enums[0].name.span) else {
            continue;
        };
        let Some(failure) = resolution.symbol_at(types.module.structs[0].name.span) else {
            continue;
        };
        for export in &package.exports {
            let tree = if let Some(output) = &export.structured {
                let mut cursor =
                    (16 + export.signature.detail_capacity().unwrap()).next_multiple_of(8);
                let Some(node) = bind(output, &types.module, resolution, info, &mut cursor) else {
                    continue;
                };
                Some(Arc::new(node))
            } else {
                None
            };
            let success = tree
                .as_deref()
                .map(FrameNode::ty)
                .unwrap_or_else(|| Type::Primitive(export.signature.result()));
            let Some((result, _, _)) = info
                .result_bindings()
                .find(|(_, ok, err)| *ok == success && *err == Type::Struct(failure))
            else {
                continue;
            };
            bindings.push((
                export.operation,
                yom_mir::FrameResult {
                    result,
                    failure,
                    kind,
                    detail,
                },
                tree,
            ));
        }
    }
    bindings
}

/// This table is frozen before lowering; no candidate MIR data is consulted.
pub(super) fn grants(prepared: &[PreparedModule], frames: &[Binding]) -> yom_mir::ForeignGrants {
    if !prepared
        .iter()
        .any(|m| matches!(&m.body, PreparedBody::Native(_)))
    {
        return yom_mir::ForeignGrants::default();
    }
    yom_mir::ForeignGrants::operations(
        prepared
            .iter()
            .filter_map(|module| match &module.body {
                PreparedBody::Native(package) => Some(
                    package
                        .exports
                        .iter()
                        .map(|export| (export.operation, export.signature, export.symbol.clone())),
                ),
                PreparedBody::Source { .. } => None,
            })
            .flatten(),
    )
    .with_target(crate::target::DEFAULT_TARGET.triple())
    .with_frames(frames.iter().map(|(id, graph, _)| (*id, *graph)))
    .with_trees(
        frames
            .iter()
            .filter_map(|(id, _, tree)| Some((*id, tree.clone()?))),
    )
}
