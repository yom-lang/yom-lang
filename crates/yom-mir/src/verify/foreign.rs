//! ADR-048: independently check the complete public outcome graph, including
//! the identities of the two declarations and each synthetic specialization.
use super::*;

/// Checked, relocated symbols from the importing checker, never the candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameResult {
    /// Result[success, NativeFailure].
    pub result: SymbolId,
    /// NativeFailure declaration (ordinal 1).
    pub failure: SymbolId,
    /// NativeFailureKind declaration (ordinal 0).
    pub kind: SymbolId,
    /// Option[buffer].
    pub detail: SymbolId,
}

impl ForeignGrants {
    /// Bind schema 4 result graphs independently of MIR layouts.
    pub fn with_frames(
        mut self,
        frames: impl IntoIterator<Item = (crate::OperationId, FrameResult)>,
    ) -> Self {
        for (id, graph) in frames {
            self.invalid |= !matches!(self.signatures.get(&id), Some(ForeignSignature::Frame(_)));
            self.invalid |= self
                .frames
                .insert(id, graph)
                .is_some_and(|old| old != graph);
        }
        self
    }
}

impl Verifier {
    pub(super) fn frame_result_matches(
        &self,
        id: crate::OperationId,
        dest: Option<Type>,
        success: Primitive,
    ) -> bool {
        let Some(graph) = self.foreign_grants.frames.get(&id) else {
            return false;
        };
        if dest != Some(Type::Enum(graph.result)) {
            return false;
        }
        let Some(failure) = self.structs.get(&graph.failure) else {
            return false;
        };
        let fields = [
            ("kind", Type::Enum(graph.kind), 0),
            ("code", Type::Primitive(Primitive::I32), 8),
            ("detail", Type::Enum(graph.detail), 16),
        ];
        if failure.copyable
            || failure.collection.is_some()
            || failure.destruction_hook.is_some()
            || failure.layout != (Layout { size: 24, align: 8 })
            || !failure
                .fields
                .iter()
                .map(|f| (f.name.as_str(), f.ty, f.offset))
                .eq(fields)
        {
            return false;
        }
        let valid = |symbol, variants: &[(&str, Option<Type>)], unit| {
            let Some(info) = self.enums.get(&symbol) else {
                return false;
            };
            let layout = if unit {
                Layout { size: 4, align: 4 }
            } else {
                Layout { size: 16, align: 8 }
            };
            info.copyable == unit
                && info.layout == layout
                && info.payload_offset == layout.align
                && info.variants.len() == variants.len()
                && info.variants.iter().zip(variants).enumerate().all(
                    |(i, (actual, (name, payload)))| {
                        actual.name == *name
                            && actual.discriminant as usize == i
                            && actual
                                .payload
                                .iter()
                                .map(|f| (f.ty, f.offset))
                                .eq(payload.map(|ty| (ty, 8)))
                    },
                )
        };
        valid(
            graph.kind,
            &[("Transport", None), ("Protocol", None), ("Domain", None)],
            true,
        ) && valid(
            graph.detail,
            &[
                ("None", None),
                ("Some", Some(Type::Primitive(Primitive::Buffer))),
            ],
            false,
        ) && valid(
            graph.result,
            &[
                (
                    "Ok",
                    (success != Primitive::Void).then_some(Type::Primitive(success)),
                ),
                ("Err", Some(Type::Struct(graph.failure))),
            ],
            false,
        )
    }
}
