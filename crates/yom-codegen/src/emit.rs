//! Cranelift lowering for verified MIR.

use std::collections::{HashMap, HashSet};

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    Block, InstBuilder, StackSlot, TrapCode, Value as CraneliftValue, types,
};
use cranelift_codegen::isa::TargetFrontendConfig;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectModule, ObjectProduct};
use yom_mir::{
    BinaryOp, CallTarget, ConstValue, Instruction, InstructionKind, LocalId, MirFunction,
    MirModule, Operand, Terminator, TerminatorKind, TrapKind, UnaryOp,
};
use yom_source::{SourceMap, SourceSpan};
use yom_types::{Primitive, Type};

use crate::abi::{RuntimeSymbols, machine_type};
use crate::{
    CodegenError, EntryPoint, contract_clause_code, declare_main, is_entry_int_type,
    main_signature, signature_for_function, trap_code, trap_location, trap_user_code,
};

/// An emission context holding the Cranelift object module and shared symbols.
pub(crate) struct CodegenContext<'a> {
    module: ObjectModule,
    mir: &'a MirModule,
    sources: &'a SourceMap,
    runtime: RuntimeSymbols,
    strings: HashMap<String, DataId>,
    function_names: Vec<DataId>,
    function_ids: Vec<FuncId>,
    test_ids: Vec<FuncId>,
    target_config: TargetFrontendConfig,
}

impl<'a> CodegenContext<'a> {
    pub(crate) fn new(
        mut module: ObjectModule,
        mir: &'a MirModule,
        sources: &'a SourceMap,
    ) -> Result<Self, CodegenError> {
        let runtime = RuntimeSymbols::declare(&mut module)?;
        let target_config = module.target_config();

        let mut function_ids = Vec::with_capacity(mir.functions.len());
        for function in &mir.functions {
            let signature = signature_for_function(&module, function)?;
            let name = format!("yom_fn_{}", function.name);
            let id = module
                .declare_function(&name, Linkage::Local, &signature)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            function_ids.push(id);
        }
        let mut test_ids = Vec::with_capacity(mir.tests.len());
        for (index, test) in mir.tests.iter().enumerate() {
            let signature = signature_for_function(&module, &test.function)?;
            let name = format!("yom_test_{index}");
            let id = module
                .declare_function(&name, Linkage::Local, &signature)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            test_ids.push(id);
        }

        let mut strings = HashMap::new();
        let mut seen = HashSet::new();
        for string in collect_string_literals(mir) {
            if !seen.insert(string.clone()) {
                continue;
            }
            let data_id = module
                .declare_data(
                    &format!("yom_str_{}", seen.len() - 1),
                    Linkage::Local,
                    false,
                    false,
                )
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            let mut description = DataDescription::new();
            let mut bytes = string.as_bytes().to_vec();
            bytes.push(0);
            description.define(bytes.into_boxed_slice());
            description.set_align(1);
            module
                .define_data(data_id, &description)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            strings.insert(string, data_id);
        }

        let mut function_names = Vec::with_capacity(mir.functions.len());
        for (index, function) in mir.functions.iter().enumerate() {
            let data_id = module
                .declare_data(
                    &format!("yom_fn_name_{index}"),
                    Linkage::Local,
                    false,
                    false,
                )
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            let mut description = DataDescription::new();
            let mut bytes = function.name.as_bytes().to_vec();
            bytes.push(0);
            description.define(bytes.into_boxed_slice());
            description.set_align(1);
            module
                .define_data(data_id, &description)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            function_names.push(data_id);
        }

        Ok(Self {
            module,
            mir,
            sources,
            runtime,
            strings,
            function_names,
            function_ids,
            test_ids,
            target_config,
        })
    }

    pub(crate) fn finish(self) -> ObjectProduct {
        self.module.finish()
    }

    pub(crate) fn emit_module(&mut self, entry: EntryPoint) -> Result<(), CodegenError> {
        let mir = self.mir;
        for (index, function) in mir.functions.iter().enumerate() {
            let func_id = self.function_ids[index];
            let name_data = self.function_names[index];
            self.emit_function(function, func_id, Some(name_data))?;
        }
        for (index, test) in mir.tests.iter().enumerate() {
            let func_id = self.test_ids[index];
            self.emit_function(&test.function, func_id, None)?;
        }
        match entry {
            EntryPoint::Main => {
                let Some(index) = mir
                    .functions
                    .iter()
                    .position(|function| function.name == "main")
                else {
                    return Err(CodegenError::MissingEntryPoint(
                        "function `main` was not found".to_owned(),
                    ));
                };
                let main = &mir.functions[index];
                if !main.params.is_empty()
                    || !(main.return_type.is_void() || is_entry_int_type(main.return_type))
                {
                    return Err(CodegenError::UnsupportedEntryPoint(
                        "entry point `main` must take no parameters and return `void` or `int`"
                            .to_owned(),
                    ));
                }
                let main_id = self.function_ids[index];
                self.emit_entry_wrapper(main_id, Some(main.return_type))?;
            }
            EntryPoint::Test(index) => {
                let Some(test) = mir.tests.get(index) else {
                    return Err(CodegenError::MissingEntryPoint(format!(
                        "test index {index} was not found"
                    )));
                };
                if !test.function.return_type.is_void() || !test.function.params.is_empty() {
                    return Err(CodegenError::UnsupportedEntryPoint(
                        "test entry must be a void function with no parameters".to_owned(),
                    ));
                }
                let test_id = self.test_ids[index];
                self.emit_entry_wrapper(test_id, None)?;
            }
            EntryPoint::None => {}
        }
        Ok(())
    }

    fn emit_entry_wrapper(
        &mut self,
        callee_id: FuncId,
        callee_return: Option<Type>,
    ) -> Result<(), CodegenError> {
        let main_id = declare_main(&mut self.module)?;
        let signature = main_signature(&self.module);
        let mut context = self.module.make_context();
        context.func.signature = signature;
        let mut builder_context = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let entry = builder.create_block();
            builder.switch_to_block(entry);
            builder.append_block_params_for_function_params(entry);
            let callee_ref = self.module.declare_func_in_func(callee_id, builder.func);
            let call = builder.ins().call(callee_ref, &[]);
            let exit_code = match callee_return {
                None => builder.ins().iconst(types::I32, 0),
                Some(return_type) if return_type.is_void() => builder.ins().iconst(types::I32, 0),
                Some(_) => {
                    let values = builder.inst_results(call);
                    let Some(&value) = values.first() else {
                        return Err(CodegenError::Unsupported(
                            "int-returning `main` produced no call result".to_owned(),
                        ));
                    };
                    builder.ins().ireduce(types::I32, value)
                }
            };
            builder.ins().return_(&[exit_code]);
            builder.seal_all_blocks();
            builder.finalize(self.target_config);
        }
        self.module
            .define_function(main_id, &mut context)
            .map_err(|error| CodegenError::Module(error.to_string()))
    }

    fn emit_function(
        &mut self,
        function: &MirFunction,
        func_id: FuncId,
        function_name_data: Option<DataId>,
    ) -> Result<(), CodegenError> {
        let signature = signature_for_function(&self.module, function)?;
        let mut context = self.module.make_context();
        context.func.signature = signature;
        let mut builder_context = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let block_map: Vec<Block> = function
                .blocks
                .iter()
                .map(|_| builder.create_block())
                .collect();
            let Some(&entry_block) = block_map.first() else {
                return Err(CodegenError::Unsupported(format!(
                    "function `{}` has no basic blocks",
                    function.name
                )));
            };
            builder.switch_to_block(entry_block);
            builder.append_block_params_for_function_params(entry_block);
            let parameter_values = builder.block_params(entry_block).to_vec();

            let slots: Vec<StackSlot> = function
                .locals
                .iter()
                .map(|_| {
                    builder
                        .func
                        .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ))
                })
                .collect();

            for (param, value) in function.params.iter().zip(parameter_values) {
                let Some(slot) = slots.get(param.index()) else {
                    return Err(CodegenError::Unsupported(format!(
                        "function `{}` parameter {param} is out of range",
                        function.name
                    )));
                };
                builder.ins().stack_store(types::I64, value, *slot, 0);
            }

            for (block_index, block) in function.blocks.iter().enumerate() {
                if block_index != 0 {
                    builder.switch_to_block(block_map[block_index]);
                }
                for instruction in &block.instructions {
                    self.emit_instruction(&mut builder, function, instruction, &slots)?;
                }
                self.emit_terminator(
                    &mut builder,
                    function,
                    &block.terminator,
                    &slots,
                    &block_map,
                    function_name_data,
                )?;
            }
            builder.seal_all_blocks();
            builder.finalize(self.target_config);
        }
        self.module
            .define_function(func_id, &mut context)
            .map_err(|error| CodegenError::Module(error.to_string()))
    }

    fn emit_instruction(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        instruction: &Instruction,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let span = instruction.span;
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                let ty = local_type(function, *dest)?;
                let value = self.materialize_const(builder, value, ty)?;
                store_local(builder, *dest, slots, value)
            }
            InstructionKind::Copy { dest, source } => {
                let ty = local_type(function, *dest)?;
                let value = self.emit_operand(builder, source, ty, function, slots)?;
                store_local(builder, *dest, slots, value)
            }
            InstructionKind::Unary { dest, op, operand } => {
                let ty = local_type(function, *dest)?;
                let value = self.emit_operand(builder, operand, ty, function, slots)?;
                let result = self.emit_unary(builder, *op, ty, value, span)?;
                store_local(builder, *dest, slots, result)
            }
            InstructionKind::Binary {
                dest,
                op,
                operand_ty,
                lhs,
                rhs,
            } => {
                let left = self.emit_operand(builder, lhs, *operand_ty, function, slots)?;
                let right = self.emit_operand(builder, rhs, *operand_ty, function, slots)?;
                let result = if op.is_comparison() {
                    self.emit_comparison(builder, *op, *operand_ty, left, right)?
                } else {
                    self.emit_arithmetic(builder, *op, *operand_ty, left, right, span)?
                };
                store_local(builder, *dest, slots, result)
            }
            InstructionKind::Call { dest, target, args } => {
                self.emit_call(builder, function, *dest, *target, args, slots)
            }
        }
    }

    fn emit_terminator(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        terminator: &Terminator,
        slots: &[StackSlot],
        block_map: &[Block],
        function_name_data: Option<DataId>,
    ) -> Result<(), CodegenError> {
        match &terminator.kind {
            TerminatorKind::Goto { target } => {
                let block = block_at(block_map, *target)?;
                builder.ins().jump(block, &[]);
                Ok(())
            }
            TerminatorKind::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let condition =
                    self.emit_operand(builder, condition, Type::bool(), function, slots)?;
                let then_block = block_at(block_map, *then_block)?;
                let else_block = block_at(block_map, *else_block)?;
                builder
                    .ins()
                    .brif(condition, then_block, &[], else_block, &[]);
                Ok(())
            }
            TerminatorKind::Return { value } => {
                if let Some(value) = value {
                    let value =
                        self.emit_operand(builder, value, function.return_type, function, slots)?;
                    builder.ins().return_(&[value]);
                } else {
                    builder.ins().return_(&[]);
                }
                Ok(())
            }
            TerminatorKind::Trap { kind } => {
                if contract_clause_code(*kind).is_some() {
                    self.emit_contract_trap(builder, terminator.span, *kind, function_name_data)
                } else {
                    self.emit_runtime_trap(builder, terminator.span, *kind)
                }
            }
        }
    }

    fn emit_operand(
        &mut self,
        builder: &mut FunctionBuilder,
        operand: &Operand,
        expected: Type,
        function: &MirFunction,
        slots: &[StackSlot],
    ) -> Result<CraneliftValue, CodegenError> {
        match operand {
            Operand::Local(local) => {
                let slot = slots.get(local.index()).ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "undefined local {local} in `{}`",
                        function.name
                    ))
                })?;
                let machine = machine_type(expected).ok_or_else(|| {
                    CodegenError::Unsupported(format!("no machine type for `{expected}`"))
                })?;
                Ok(builder.ins().stack_load(types::I64, machine, *slot, 0))
            }
            Operand::Const(value) => self.materialize_const(builder, value, expected),
        }
    }

    fn materialize_const(
        &mut self,
        builder: &mut FunctionBuilder,
        value: &ConstValue,
        expected: Type,
    ) -> Result<CraneliftValue, CodegenError> {
        let Some(primitive) = expected.as_primitive() else {
            return Err(CodegenError::Unsupported(format!(
                "constant has invalid expected type `{expected}`"
            )));
        };
        match (value, primitive) {
            (ConstValue::Bool(value), Primitive::Bool) => {
                Ok(builder.ins().iconst(types::I8, i64::from(*value)))
            }
            (ConstValue::Int(value), p) if p.is_signed_integer() => {
                let machine = machine_type(expected).ok_or_else(|| {
                    CodegenError::Unsupported(format!("no machine type for `{expected}`"))
                })?;
                Ok(builder.ins().iconst(machine, *value))
            }
            (ConstValue::Uint(value), p) if p.is_unsigned_integer() => {
                let machine = machine_type(expected).ok_or_else(|| {
                    CodegenError::Unsupported(format!("no machine type for `{expected}`"))
                })?;
                Ok(builder.ins().iconst(machine, *value as i64))
            }
            (ConstValue::Float32(value), Primitive::F32) => Ok(builder.ins().f32const(*value)),
            (ConstValue::Float64(value), Primitive::F64 | Primitive::Float) => {
                Ok(builder.ins().f64const(*value))
            }
            (ConstValue::String(value), Primitive::String) => {
                let data_id = self.strings.get(value).copied().ok_or_else(|| {
                    CodegenError::Unsupported("string literal data was not interned".to_owned())
                })?;
                let global = self.module.declare_data_in_func(data_id, builder.func);
                Ok(builder.ins().symbol_value(types::I64, global))
            }
            _ => Err(CodegenError::Unsupported(format!(
                "{} constant cannot be materialized as `{expected}`",
                value.kind_name()
            ))),
        }
    }

    fn emit_unary(
        &mut self,
        builder: &mut FunctionBuilder,
        op: UnaryOp,
        ty: Type,
        value: CraneliftValue,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let Some(primitive) = ty.as_primitive() else {
            return Err(CodegenError::Unsupported("invalid unary type".to_owned()));
        };
        match op {
            UnaryOp::Not => Ok(builder.ins().icmp_imm_s(IntCC::Equal, value, 0)),
            UnaryOp::Neg => {
                if primitive.is_signed_integer() {
                    let min = min_value(primitive);
                    let is_min = builder.ins().icmp_imm_s(IntCC::Equal, value, min);
                    self.guard_trap(builder, is_min, span, TrapKind::Overflow)?;
                    Ok(builder.ins().ineg(value))
                } else if primitive.is_float() {
                    Ok(builder.ins().fneg(value))
                } else {
                    Err(CodegenError::Unsupported(format!(
                        "unary `-` is not supported for `{ty}`"
                    )))
                }
            }
        }
    }

    fn emit_arithmetic(
        &mut self,
        builder: &mut FunctionBuilder,
        op: BinaryOp,
        operand_ty: Type,
        left: CraneliftValue,
        right: CraneliftValue,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let Some(primitive) = operand_ty.as_primitive() else {
            return Err(CodegenError::Unsupported(
                "arithmetic operand type is invalid".to_owned(),
            ));
        };
        if primitive.is_integer() {
            let signed = primitive.is_signed_integer();
            match op {
                BinaryOp::Add => {
                    let (result, overflow) = if signed {
                        builder.ins().sadd_overflow(left, right)
                    } else {
                        builder.ins().uadd_overflow(left, right)
                    };
                    self.guard_trap(builder, overflow, span, TrapKind::Overflow)?;
                    Ok(result)
                }
                BinaryOp::Sub => {
                    let (result, overflow) = if signed {
                        builder.ins().ssub_overflow(left, right)
                    } else {
                        builder.ins().usub_overflow(left, right)
                    };
                    self.guard_trap(builder, overflow, span, TrapKind::Overflow)?;
                    Ok(result)
                }
                BinaryOp::Mul => {
                    let (result, overflow) = if signed {
                        builder.ins().smul_overflow(left, right)
                    } else {
                        builder.ins().umul_overflow(left, right)
                    };
                    self.guard_trap(builder, overflow, span, TrapKind::Overflow)?;
                    Ok(result)
                }
                BinaryOp::Div | BinaryOp::Rem => {
                    let is_zero = builder.ins().icmp_imm_s(IntCC::Equal, right, 0);
                    self.guard_trap(builder, is_zero, span, TrapKind::DivideByZero)?;
                    if signed {
                        let min = min_value(primitive);
                        let is_min = builder.ins().icmp_imm_s(IntCC::Equal, left, min);
                        let is_neg_one = builder.ins().icmp_imm_s(IntCC::Equal, right, -1);
                        let overflow = builder.ins().band(is_min, is_neg_one);
                        self.guard_trap(builder, overflow, span, TrapKind::Overflow)?;
                    }
                    let result = match (op, signed) {
                        (BinaryOp::Div, true) => builder.ins().sdiv(left, right),
                        (BinaryOp::Div, false) => builder.ins().udiv(left, right),
                        (BinaryOp::Rem, true) => builder.ins().srem(left, right),
                        (BinaryOp::Rem, false) => builder.ins().urem(left, right),
                        _ => unreachable!(),
                    };
                    Ok(result)
                }
                _ => Err(CodegenError::Unsupported(format!(
                    "operator {op:?} is not an arithmetic operation"
                ))),
            }
        } else if primitive == Primitive::F32 {
            match op {
                BinaryOp::Add => Ok(builder.ins().fadd(left, right)),
                BinaryOp::Sub => Ok(builder.ins().fsub(left, right)),
                BinaryOp::Mul => Ok(builder.ins().fmul(left, right)),
                BinaryOp::Div => {
                    let zero = builder.ins().f32const(0.0);
                    let is_zero = builder.ins().fcmp(FloatCC::Equal, right, zero);
                    self.guard_trap(builder, is_zero, span, TrapKind::DivideByZero)?;
                    Ok(builder.ins().fdiv(left, right))
                }
                _ => Err(CodegenError::Unsupported(format!(
                    "operator {op:?} is not supported for `{operand_ty}`"
                ))),
            }
        } else if matches!(primitive, Primitive::F64 | Primitive::Float) {
            match op {
                BinaryOp::Add => Ok(builder.ins().fadd(left, right)),
                BinaryOp::Sub => Ok(builder.ins().fsub(left, right)),
                BinaryOp::Mul => Ok(builder.ins().fmul(left, right)),
                BinaryOp::Div => {
                    let zero = builder.ins().f64const(0.0);
                    let is_zero = builder.ins().fcmp(FloatCC::Equal, right, zero);
                    self.guard_trap(builder, is_zero, span, TrapKind::DivideByZero)?;
                    Ok(builder.ins().fdiv(left, right))
                }
                _ => Err(CodegenError::Unsupported(format!(
                    "operator {op:?} is not supported for `{operand_ty}`"
                ))),
            }
        } else {
            Err(CodegenError::Unsupported(format!(
                "arithmetic is not supported for `{operand_ty}`"
            )))
        }
    }

    fn emit_comparison(
        &mut self,
        builder: &mut FunctionBuilder,
        op: BinaryOp,
        operand_ty: Type,
        left: CraneliftValue,
        right: CraneliftValue,
    ) -> Result<CraneliftValue, CodegenError> {
        let Some(primitive) = operand_ty.as_primitive() else {
            return Err(CodegenError::Unsupported(
                "comparison operand type is invalid".to_owned(),
            ));
        };
        if primitive == Primitive::String {
            let func_ref = self
                .module
                .declare_func_in_func(self.runtime.strcmp, builder.func);
            let call = builder.ins().call(func_ref, &[left, right]);
            let Some(&result) = builder.inst_results(call).first() else {
                return Err(CodegenError::Unsupported(
                    "strcmp call returned no result".to_owned(),
                ));
            };
            let cc = if op == BinaryOp::Eq {
                IntCC::Equal
            } else {
                IntCC::NotEqual
            };
            return Ok(builder.ins().icmp_imm_s(cc, result, 0));
        }
        if primitive == Primitive::F32 || matches!(primitive, Primitive::F64 | Primitive::Float) {
            let cc = match op {
                BinaryOp::Eq => FloatCC::Equal,
                BinaryOp::Ne => FloatCC::NotEqual,
                BinaryOp::Lt => FloatCC::LessThan,
                BinaryOp::Le => FloatCC::LessThanOrEqual,
                BinaryOp::Gt => FloatCC::GreaterThan,
                BinaryOp::Ge => FloatCC::GreaterThanOrEqual,
                _ => {
                    return Err(CodegenError::Unsupported(format!(
                        "operator {op:?} is not a comparison"
                    )));
                }
            };
            return Ok(builder.ins().fcmp(cc, left, right));
        }
        let cc = match op {
            BinaryOp::Eq => IntCC::Equal,
            BinaryOp::Ne => IntCC::NotEqual,
            BinaryOp::Lt if primitive.is_signed_integer() => IntCC::SignedLessThan,
            BinaryOp::Le if primitive.is_signed_integer() => IntCC::SignedLessThanOrEqual,
            BinaryOp::Gt if primitive.is_signed_integer() => IntCC::SignedGreaterThan,
            BinaryOp::Ge if primitive.is_signed_integer() => IntCC::SignedGreaterThanOrEqual,
            BinaryOp::Lt => IntCC::UnsignedLessThan,
            BinaryOp::Le => IntCC::UnsignedLessThanOrEqual,
            BinaryOp::Gt => IntCC::UnsignedGreaterThan,
            BinaryOp::Ge => IntCC::UnsignedGreaterThanOrEqual,
            _ => {
                return Err(CodegenError::Unsupported(format!(
                    "operator {op:?} is not a comparison"
                )));
            }
        };
        Ok(builder.ins().icmp(cc, left, right))
    }

    fn emit_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        dest: Option<LocalId>,
        target: CallTarget,
        args: &[Operand],
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        match target {
            CallTarget::Print => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "`print` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let arg = &args[0];
                let arg_ty = operand_type(function, arg)?;
                let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                let Some(primitive) = arg_ty.as_primitive() else {
                    return Err(CodegenError::Unsupported(format!(
                        "`print` argument has invalid type `{arg_ty}`"
                    )));
                };
                let (func_id, argument) = match primitive {
                    Primitive::Bool => (self.runtime.print_bool, to_i64(builder, value, false)),
                    Primitive::I8
                    | Primitive::I16
                    | Primitive::I32
                    | Primitive::Int
                    | Primitive::I64 => (self.runtime.print_int, to_i64(builder, value, true)),
                    Primitive::U8
                    | Primitive::U16
                    | Primitive::U32
                    | Primitive::U64
                    | Primitive::Usize => (self.runtime.print_uint, to_i64(builder, value, false)),
                    Primitive::F32 => (self.runtime.print_f32, value),
                    Primitive::F64 | Primitive::Float => (self.runtime.print_f64, value),
                    Primitive::String => (self.runtime.puts, value),
                    Primitive::Void => {
                        return Err(CodegenError::Unsupported(
                            "`print` argument has type `void`".to_owned(),
                        ));
                    }
                };
                let func_ref = self.module.declare_func_in_func(func_id, builder.func);
                builder.ins().call(func_ref, &[argument]);
                Ok(())
            }
            CallTarget::Function(symbol) => {
                let Some(callee_index) = self
                    .mir
                    .functions
                    .iter()
                    .position(|candidate| candidate.symbol == Some(symbol))
                else {
                    return Err(CodegenError::Unsupported(format!(
                        "call to unknown function symbol {symbol}"
                    )));
                };
                let mir = self.mir;
                let callee = &mir.functions[callee_index];
                let mut values = Vec::with_capacity(args.len());
                for (index, arg) in args.iter().enumerate() {
                    let expected = callee
                        .params
                        .get(index)
                        .and_then(|param| callee.locals.get(param.index()))
                        .map(|local| local.ty)
                        .ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "call to `{}` has an out-of-range argument index",
                                callee.name
                            ))
                        })?;
                    values.push(self.emit_operand(builder, arg, expected, function, slots)?);
                }
                let callee_id = self.function_ids[callee_index];
                let func_ref = self.module.declare_func_in_func(callee_id, builder.func);
                let call = builder.ins().call(func_ref, &values);
                if let Some(dest) = dest {
                    let results = builder.inst_results(call);
                    let Some(&result) = results.first() else {
                        return Err(CodegenError::Unsupported(format!(
                            "non-void call to `{}` produced no result",
                            callee.name
                        )));
                    };
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
        }
    }

    fn guard_trap(
        &mut self,
        builder: &mut FunctionBuilder,
        condition: CraneliftValue,
        span: SourceSpan,
        kind: TrapKind,
    ) -> Result<(), CodegenError> {
        let trap_block = builder.create_block();
        let continuation = builder.create_block();
        builder
            .ins()
            .brif(condition, trap_block, &[], continuation, &[]);
        builder.switch_to_block(trap_block);
        self.emit_runtime_trap(builder, span, kind)?;
        builder.switch_to_block(continuation);
        Ok(())
    }

    fn emit_contract_trap(
        &mut self,
        builder: &mut FunctionBuilder,
        span: SourceSpan,
        kind: TrapKind,
        function_name_data: Option<DataId>,
    ) -> Result<(), CodegenError> {
        let Some(clause_code) = contract_clause_code(kind) else {
            return Err(CodegenError::Unsupported(format!(
                "trap kind {kind:?} is not a contract trap"
            )));
        };
        let Some(name_data) = function_name_data else {
            return Err(CodegenError::Unsupported(
                "contract trap emitted outside a named module function".to_owned(),
            ));
        };
        let (line, column) = trap_location(self.sources, span);
        let name_global = self.module.declare_data_in_func(name_data, builder.func);
        let name_pointer = builder.ins().symbol_value(types::I64, name_global);
        let trap_ref = self
            .module
            .declare_func_in_func(self.runtime.contract_trap, builder.func);
        let kind_value = builder.ins().iconst(types::I64, clause_code);
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        builder.ins().call(
            trap_ref,
            &[kind_value, name_pointer, line_value, column_value],
        );
        builder
            .ins()
            .trap(TrapCode::unwrap_user(trap_user_code(kind)));
        Ok(())
    }

    fn emit_runtime_trap(
        &mut self,
        builder: &mut FunctionBuilder,
        span: SourceSpan,
        kind: TrapKind,
    ) -> Result<(), CodegenError> {
        let (line, column) = trap_location(self.sources, span);
        let trap_ref = self
            .module
            .declare_func_in_func(self.runtime.trap, builder.func);
        let kind_value = builder.ins().iconst(types::I64, trap_code(kind));
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        builder
            .ins()
            .call(trap_ref, &[kind_value, line_value, column_value]);
        builder
            .ins()
            .trap(TrapCode::unwrap_user(trap_user_code(kind)));
        Ok(())
    }
}

fn local_type(function: &MirFunction, local: LocalId) -> Result<Type, CodegenError> {
    function
        .locals
        .get(local.index())
        .map(|entry| entry.ty)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!("undefined local {local} in `{}`", function.name))
        })
}

fn operand_type(function: &MirFunction, operand: &Operand) -> Result<Type, CodegenError> {
    match operand {
        Operand::Local(local) => local_type(function, *local),
        Operand::Const(value) => Ok(match value {
            ConstValue::Bool(_) => Type::bool(),
            ConstValue::Int(_) => Type::int(),
            ConstValue::Uint(_) => Type::primitive(Primitive::U64),
            ConstValue::Float32(_) => Type::primitive(Primitive::F32),
            ConstValue::Float64(_) => Type::primitive(Primitive::Float),
            ConstValue::String(_) => Type::primitive(Primitive::String),
        }),
    }
}

fn store_local(
    builder: &mut FunctionBuilder,
    dest: LocalId,
    slots: &[StackSlot],
    value: CraneliftValue,
) -> Result<(), CodegenError> {
    let Some(slot) = slots.get(dest.index()) else {
        return Err(CodegenError::Unsupported(format!(
            "undefined destination local {dest}"
        )));
    };
    builder.ins().stack_store(types::I64, value, *slot, 0);
    Ok(())
}

fn block_at(block_map: &[Block], block: yom_mir::BlockId) -> Result<Block, CodegenError> {
    block_map
        .get(block.index())
        .copied()
        .ok_or_else(|| CodegenError::Unsupported(format!("undefined block {block}")))
}

fn to_i64(builder: &mut FunctionBuilder, value: CraneliftValue, signed: bool) -> CraneliftValue {
    let ty = builder.func.dfg.value_type(value);
    if ty == types::I64 {
        return value;
    }
    if signed {
        builder.ins().sextend(types::I64, value)
    } else {
        builder.ins().uextend(types::I64, value)
    }
}

fn min_value(primitive: Primitive) -> i64 {
    match primitive {
        Primitive::I8 => i8::MIN as i64,
        Primitive::I16 => i16::MIN as i64,
        Primitive::I32 => i32::MIN as i64,
        Primitive::Int | Primitive::I64 => i64::MIN,
        _ => 0,
    }
}

fn collect_string_literals(mir: &MirModule) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut strings = Vec::new();
    let functions = mir
        .functions
        .iter()
        .chain(mir.tests.iter().map(|test| &test.function));
    for function in functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                match &instruction.kind {
                    InstructionKind::Const { value, .. } => {
                        push_string(value, &mut seen, &mut strings);
                    }
                    InstructionKind::Copy { source, .. } => {
                        push_operand_string(source, &mut seen, &mut strings);
                    }
                    InstructionKind::Unary { operand, .. } => {
                        push_operand_string(operand, &mut seen, &mut strings);
                    }
                    InstructionKind::Binary { lhs, rhs, .. } => {
                        push_operand_string(lhs, &mut seen, &mut strings);
                        push_operand_string(rhs, &mut seen, &mut strings);
                    }
                    InstructionKind::Call { args, .. } => {
                        for arg in args {
                            push_operand_string(arg, &mut seen, &mut strings);
                        }
                    }
                }
            }
            match &block.terminator.kind {
                TerminatorKind::Branch { condition, .. } => {
                    push_operand_string(condition, &mut seen, &mut strings);
                }
                TerminatorKind::Return { value: Some(value) } => {
                    push_operand_string(value, &mut seen, &mut strings);
                }
                _ => {}
            }
        }
    }
    strings
}

fn push_operand_string(operand: &Operand, seen: &mut HashSet<String>, strings: &mut Vec<String>) {
    if let Operand::Const(value) = operand {
        push_string(value, seen, strings);
    }
}

fn push_string(value: &ConstValue, seen: &mut HashSet<String>, strings: &mut Vec<String>) {
    if let ConstValue::String(value) = value
        && seen.insert(value.clone())
    {
        strings.push(value.clone());
    }
}
