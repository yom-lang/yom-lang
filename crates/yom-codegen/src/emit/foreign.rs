//! ADR-048 frame transport. No frame address is stored in a Yom value.
use super::*;
use crate::abi::{declare_frame_import, declare_import};

impl CodegenContext<'_> {
    pub(super) fn release_frame(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: LocalId,
    ) -> Result<(), CodegenError> {
        let Some(&slot) = self.frame_slots.get(&dest) else {
            return Ok(());
        };
        let release = declare_import(
            &mut self.module,
            self.target,
            "yom_frame_release",
            &[types::I64],
            None,
        )?;
        let release = self.module.declare_func_in_func(release, builder.func);
        let address = builder.ins().stack_addr(types::I64, slot, 0);
        builder.ins().call(release, &[address]);
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "verified call operands and emission context"
    )]
    pub(super) fn emit_frame_call(
        &mut self,
        builder: &mut FunctionBuilder,
        operation: yom_mir::OperationId,
        signature: yom_mir::ForeignSignature,
        symbol: &str,
        dest: LocalId,
        mut words: Vec<CraneliftValue>,
        slots: &[StackSlot],
        span: SourceSpan,
    ) -> Result<(), CodegenError> {
        let Some(&slot) = self.frame_slots.get(&dest) else {
            return Err(CodegenError::Unsupported(
                "missing native cleanup slot".into(),
            ));
        };
        let holder = builder.ins().stack_addr(types::I64, slot, 0);
        let capacity = builder
            .ins()
            .iconst(types::I64, i64::from(signature.detail_capacity().unwrap()));
        let tree = self.verified.frame_tree(operation);
        let (width, size, open_name, check_name) = if let Some(node) = &tree {
            let (plan, size) = super::structured::plan(builder, node);
            (plan, size, "yom_tree_open", "yom_tree_check")
        } else {
            let width = match signature.result() {
                Primitive::Void => 0,
                Primitive::Bool => 9,
                p => p.layout().size as i64,
            };
            (
                builder.ins().iconst(types::I64, width),
                16,
                "yom_frame_open",
                "yom_frame_check",
            )
        };
        let (line, column) = env_call_location(builder, self.sources, span);
        let open = declare_import(
            &mut self.module,
            self.target,
            open_name,
            &[types::I64; 5],
            Some(types::I64),
        )?;
        let open = self.module.declare_func_in_func(open, builder.func);
        let call = builder
            .ins()
            .call(open, &[holder, capacity, width, line, column]);
        words.push(builder.inst_results(call)[0]);
        let provider =
            declare_frame_import(&mut self.module, self.target, symbol, signature.params())?;
        let provider = self.module.declare_func_in_func(provider, builder.func);
        let call = builder.ins().call(provider, &words);
        let status = builder.inst_results(call)[0];
        let out = builder
            .func
            .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                size,
                3,
            ));
        let address = builder.ins().stack_addr(types::I64, out, 0);
        let mut params = [types::I64; 7];
        params[1] = types::I32;
        let check = declare_import(
            &mut self.module,
            self.target,
            check_name,
            &params,
            Some(types::I32),
        )?;
        let check = self.module.declare_func_in_func(check, builder.func);
        let call = builder.ins().call(
            check,
            &[holder, status, capacity, width, address, line, column],
        );
        let tag = builder.inst_results(call)[0];
        let success = builder.ins().icmp_imm_s(IntCC::Equal, tag, -1);
        let ok = builder.create_block();
        let err = builder.create_block();
        let join = builder.create_block();
        let shell = Layout { size: 16, align: 8 };
        builder.ins().brif(success, ok, &[], err, &[]);
        builder.switch_to_block(ok);
        let result = self.emit_tagged_shell(builder, shell, 0, span)?;
        if let Some(node) = &tree {
            let value = self.emit_tree(builder, node, out, &mut 0, span)?;
            builder.ins().store(MemFlagsData::new(), value, result, 8);
        } else if let Some(machine) =
            machine_type_for_target(self.target, Type::Primitive(signature.result()))
        {
            let value = builder.ins().stack_load(types::I64, machine, out, 0);
            builder.ins().store(MemFlagsData::new(), value, result, 8);
        }
        store_local(builder, dest, slots, result)?;
        builder.ins().jump(join, &[]);

        builder.switch_to_block(err);
        // These offsets and tags are checked against the exact declaration
        // and specialization symbols by frame_result_matches before emission.
        let kind = self.emit_alloc(builder, Layout { size: 4, align: 4 }, span)?;
        builder.ins().store(MemFlagsData::new(), tag, kind, 0);
        let code = builder.ins().stack_load(types::I64, types::I32, out, 0);
        let detail = builder.ins().stack_load(types::I64, types::I64, out, 8);
        let present = builder.ins().icmp_imm_s(IntCC::NotEqual, detail, 0);
        let presence = builder.ins().uextend(types::I32, present);
        let option = self.emit_alloc(builder, shell, span)?;
        builder
            .ins()
            .store(MemFlagsData::new(), presence, option, 0);
        builder.ins().store(MemFlagsData::new(), detail, option, 8);
        let failure = self.emit_alloc(builder, Layout { size: 24, align: 8 }, span)?;
        builder.ins().store(MemFlagsData::new(), kind, failure, 0);
        builder.ins().store(MemFlagsData::new(), code, failure, 8);
        builder
            .ins()
            .store(MemFlagsData::new(), option, failure, 16);
        let result = self.emit_result_with_payload(builder, shell, 1, 8, failure, span)?;
        store_local(builder, dest, slots, result)?;
        builder.ins().jump(join, &[]);
        builder.switch_to_block(join);
        Ok(())
    }
}
