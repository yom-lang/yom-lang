//! ADR-048: independently check the complete public outcome graph, including
//! the identities of the two declarations and each synthetic specialization.
use super::*;

/// A checked logical node. Offsets refer to wire bytes, not Yom fields.
/// A parent option governs every descendant; field IDs are vector indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameNode {
    /// Scalar (capacity zero), string or buffer.
    Leaf(Primitive, u32, u32),
    /// Specialization, presence offset and payload.
    Optional(SymbolId, u32, Box<Self>),
    /// Declaration and ordered fields.
    Record(SymbolId, Vec<(String, Self)>),
}

impl FrameNode {
    /// Exact graph-local payload.
    pub fn ty(&self) -> Type {
        match self {
            Self::Leaf(p, ..) => Type::Primitive(*p),
            Self::Optional(id, ..) => Type::Enum(*id),
            Self::Record(id, ..) => Type::Struct(*id),
        }
    }

    fn copyable(&self) -> bool {
        match self {
            Self::Leaf(p, ..) => !matches!(p, Primitive::String | Primitive::Buffer),
            Self::Optional(_, _, child) => child.copyable(),
            Self::Record(_, fields) => fields.iter().all(|(_, f)| f.copyable()),
        }
    }
}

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
    /// Bind checked trees before lowering. Conflicts invalidate the grant set.
    pub fn with_trees(
        mut self,
        trees: impl IntoIterator<Item = (crate::OperationId, std::sync::Arc<FrameNode>)>,
    ) -> Self {
        for (id, tree) in trees {
            self.invalid |= !self.frames.contains_key(&id)
                || !matches!(self.signatures.get(&id), Some(ForeignSignature::Frame(f)) if f.result.is_none());
            self.invalid |= self
                .trees
                .insert(id, tree.clone())
                .is_some_and(|old| old != tree);
        }
        self
    }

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
    fn valid_node(
        &self,
        node: &FrameNode,
        depth: usize,
        count: &mut usize,
        cursor: &mut u32,
    ) -> bool {
        if depth > 8 {
            return false;
        }
        if let FrameNode::Record(id, fields) = node {
            let Some(info) = self.structs.get(id) else {
                return false;
            };
            if fields.is_empty()
                || fields.len() != info.fields.len()
                || info.collection.is_some()
                || info.destruction_hook.is_some()
            {
                return false;
            }
            let mut types = Vec::new();
            for ((name, child), field) in fields.iter().zip(&info.fields) {
                if field.name != *name
                    || field.ty != child.ty()
                    || !self.valid_node(child, depth + 1, count, cursor)
                {
                    return false;
                }
                types.push(field.ty);
            }
            return struct_slot_layout(&types).is_ok_and(|(layout, offsets)| {
                layout == info.layout
                    && info.copyable == node.copyable()
                    && info.fields.iter().map(|f| f.offset).eq(offsets)
            });
        }
        *count += 1;
        if *count > 64 {
            return false;
        }
        let start = *cursor;
        *cursor += 8;
        match node {
            FrameNode::Leaf(p, offset, capacity) => {
                if *offset != start || *capacity > 16_777_216 {
                    return false;
                }
                *cursor = (*cursor + capacity).next_multiple_of(8);
                *cursor <= 33_554_432
                    && match p {
                        Primitive::Buffer | Primitive::String => true,
                        Primitive::Void | Primitive::Int | Primitive::Usize | Primitive::Float => {
                            false
                        }
                        _ => depth > 1 && *capacity == 0,
                    }
            }
            FrameNode::Optional(id, offset, child) => {
                let Some(info) = self.enums.get(id) else {
                    return false;
                };
                let Ok(slot) = slot_layout(child.ty()) else {
                    return false;
                };
                let align = slot.align.max(4);
                *offset == start
                    && self.valid_node(child, depth + 1, count, cursor)
                    && info.copyable == child.copyable()
                    && info.layout
                        == (Layout {
                            size: 2 * align,
                            align,
                        })
                    && info.payload_offset == align
                    && info.variants.len() == 2
                    && info.variants[0].name == "None"
                    && info.variants[0].discriminant == 0
                    && info.variants[0].payload.is_empty()
                    && info.variants[1].name == "Some"
                    && info.variants[1].discriminant == 1
                    && info.variants[1]
                        .payload
                        .iter()
                        .map(|f| (f.ty, f.offset))
                        .eq([(child.ty(), align)])
            }
            FrameNode::Record(..) => unreachable!(),
        }
    }

    pub(super) fn frame_result_matches(
        &self,
        id: crate::OperationId,
        dest: Option<Type>,
        signature: ForeignSignature,
    ) -> bool {
        let Some(graph) = self.foreign_grants.frames.get(&id) else {
            return false;
        };
        if dest != Some(Type::Enum(graph.result)) {
            return false;
        }
        let ForeignSignature::Frame(frame) = signature else {
            return false;
        };
        if !self.foreign_grants.symbols.contains_key(&id)
            || !matches!(
                self.foreign_grants.target.as_deref(),
                Some("x86_64-unknown-linux-gnu" | "x86_64-pc-windows-msvc")
            )
        {
            return false;
        }
        let success = match (frame.result, self.foreign_grants.trees.get(&id)) {
            (Some(p), None) => (p != Primitive::Void).then_some(Type::Primitive(p)),
            (None, Some(tree)) => {
                let mut cursor = (16 + frame.detail).next_multiple_of(8);
                let mut count = frame.len;
                if !self.valid_node(tree, 1, &mut count, &mut cursor) {
                    return false;
                }
                Some(tree.ty())
            }
            _ => return false,
        };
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
            &[("Ok", success), ("Err", Some(Type::Struct(graph.failure)))],
            false,
        )
    }
}
