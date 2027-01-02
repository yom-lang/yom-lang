//! Private schema-4 metadata. Only the initialized byte frame crosses the ABI.
use super::*;
use yom_mir::FrameNode;

// Each slot has a word (kind, one-based enclosing presence, capacity)
// and its verified byte offset. Records have no wire slot.
fn flatten(node: &FrameNode, parent: i64, words: &mut Vec<i64>) {
    match node {
        FrameNode::Record(_, fields) => {
            for (_, child) in fields {
                flatten(child, parent, words);
            }
        }
        FrameNode::Optional(_, offset, child) => {
            words.extend([10 | (parent << 8), i64::from(*offset)]);
            flatten(child, (words.len() / 2) as i64, words);
        }
        FrameNode::Leaf(p, offset, capacity) => {
            let kind = match p {
                Primitive::Bool => 9,
                Primitive::Buffer => 11,
                Primitive::String => 12,
                _ => p.layout().size as i64,
            };
            words.extend([
                kind | (parent << 8) | (i64::from(*capacity) << 16),
                i64::from(*offset),
            ]);
        }
    }
}

pub(super) fn plan(builder: &mut FunctionBuilder, root: &FrameNode) -> (CraneliftValue, u32) {
    let mut words = vec![0];
    flatten(root, 0, &mut words);
    let count = words.len() / 2;
    words[0] = count as i64;
    let slot = builder
        .func
        .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
            (words.len() * 8) as u32,
            3,
        ));
    for (i, word) in words.into_iter().enumerate() {
        let value = builder.ins().iconst(types::I64, word);
        builder
            .ins()
            .stack_store(types::I64, value, slot, (8 * i) as i32);
    }
    (
        builder.ins().stack_addr(types::I64, slot, 0),
        (count.max(2) * 8) as u32,
    )
}

impl CodegenContext<'_> {
    // Called only on the success edge, after every recoverable acquisition.
    // Remaining shell allocations have the ordinary abort-only semantics.
    pub(super) fn emit_tree(
        &mut self,
        builder: &mut FunctionBuilder,
        node: &FrameNode,
        out: StackSlot,
        index: &mut i32,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let at = *index;
        match node {
            FrameNode::Leaf(..) => {
                *index += 8;
                let machine = machine_type_for_target(self.target, node.ty()).unwrap();
                Ok(builder.ins().stack_load(types::I64, machine, out, at))
            }
            FrameNode::Optional(_, _, child) => {
                *index += 8;
                let align = slot_layout(child.ty()).unwrap().align.max(4);
                let shell = self.emit_alloc(
                    builder,
                    Layout {
                        size: 2 * align,
                        align,
                    },
                    span,
                )?;
                let tag = builder.ins().stack_load(types::I64, types::I32, out, at);
                builder.ins().store(MemFlagsData::new(), tag, shell, 0);
                let present = builder.create_block();
                let join = builder.create_block();
                builder.ins().brif(tag, present, &[], join, &[]);
                builder.switch_to_block(present);
                let value = self.emit_tree(builder, child, out, index, span)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), value, shell, align as i32);
                builder.ins().jump(join, &[]);
                builder.switch_to_block(join);
                Ok(shell)
            }
            FrameNode::Record(_, fields) => {
                let types = fields
                    .iter()
                    .map(|(_, child)| child.ty())
                    .collect::<Vec<_>>();
                let (layout, offsets) = yom_types::struct_slot_layout(&types).unwrap();
                let shell = self.emit_alloc(builder, layout, span)?;
                for ((_, child), offset) in fields.iter().zip(offsets) {
                    let value = self.emit_tree(builder, child, out, index, span)?;
                    builder
                        .ins()
                        .store(MemFlagsData::new(), value, shell, offset as i32);
                }
                Ok(shell)
            }
        }
    }
}
