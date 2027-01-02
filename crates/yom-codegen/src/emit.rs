//! Cranelift lowering for verified MIR.

mod float_conversion;
mod foreign;
mod structured;

use std::collections::{HashMap, HashSet};

use cranelift_codegen::ir::MemFlagsData;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    Block, InstBuilder, StackSlot, TrapCode, Value as CraneliftValue, types,
};
use cranelift_codegen::isa::TargetFrontendConfig;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectModule, ObjectProduct};
use yom_mir::{
    BinaryOp, CallTarget, ConstValue, Instruction, InstructionKind, LocalId, MirEnum, MirEnumField,
    MirFunction, MirModule, MirVariant, Operand, Terminator, TerminatorKind, TrapKind, UnaryOp,
};
use yom_resolve::SymbolId;
use yom_source::{SourceMap, SourceSpan};
use yom_types::{
    ArrayElement, CollectionInfo, CollectionKind, CollectionOp, EnvOp, Layout, Primitive, Type,
    array_slot_layout, slot_layout,
};

use crate::abi::{
    RuntimeSymbols, declare_foreign_import, declare_runtime_init, declare_startup_capture,
    declare_startup_release, env_runtime_symbol, machine_type_for_target, validate_env_call,
};
use crate::{
    CodegenError, EntryPoint, Target, contract_clause_code, declare_entry, entry_signature,
    is_entry_int_type, signature_for_function, trap_code, trap_location, trap_user_code,
};

/// Per-function emission state threaded through terminator emission.
struct EmitTerminatorCtx<'a> {
    slots: &'a [StackSlot],
    mut_ptr_slots: &'a [Option<StackSlot>],
    block_map: &'a [Block],
    function_name_data: Option<DataId>,
}

/// An emission context holding the Cranelift object module and shared symbols.
pub(crate) struct CodegenContext<'a> {
    module: ObjectModule,
    target: Target,
    mir: &'a MirModule,
    verified: &'a yom_mir::VerifiedMir,
    sources: &'a SourceMap,
    runtime: RuntimeSymbols,
    strings: HashMap<String, DataId>,
    contract_detail_labels: HashMap<String, DataId>,
    function_names: Vec<DataId>,
    descriptors: HashMap<Type, DataId>,
    callbacks: HashMap<CollectionCallbackKey, CollectionCallback>,
    callback_order: Vec<CollectionCallbackKey>,
    function_ids: Vec<FuncId>,
    /// Validated native-package foreign symbols declared so far in
    /// this module (ADR-034), so repeated calls share one import.
    foreign_symbols: HashMap<String, FuncId>,
    frame_slots: HashMap<LocalId, StackSlot>,
    test_ids: Vec<FuncId>,
    target_config: TargetFrontendConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CollectionCallbackKind {
    Hash,
    Equals,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CollectionCallbackKey {
    kind: CollectionCallbackKind,
    element: Type,
    target: SymbolId,
}

#[derive(Clone)]
struct CollectionCallback {
    func_id: FuncId,
    kind: CollectionCallbackKind,
    element: Type,
    target: SymbolId,
}

impl<'a> CodegenContext<'a> {
    pub(crate) fn new(
        mut module: ObjectModule,
        verified: &'a yom_mir::VerifiedMir,
        sources: &'a SourceMap,
        target: Target,
    ) -> Result<Self, CodegenError> {
        if verified
            .foreign_target()
            .is_some_and(|triple| triple != target.triple())
        {
            return Err(CodegenError::Unsupported(
                "native operation target mismatch".into(),
            ));
        }
        let mir = verified.module();
        let runtime = RuntimeSymbols::declare(&mut module, target)?;
        let target_config = module.target_config();

        let mut function_ids = Vec::with_capacity(mir.functions.len());
        for function in &mir.functions {
            let signature = signature_for_function(target, &module, function)?;
            let name = format!("yom_fn_{}", function.name);
            let id = module
                .declare_function(&name, Linkage::Local, &signature)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            function_ids.push(id);
        }
        let mut test_ids = Vec::with_capacity(mir.tests.len());
        for (index, test) in mir.tests.iter().enumerate() {
            let signature = signature_for_function(target, &module, &test.function)?;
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
            let mut bytes = function.diagnostic_name().as_bytes().to_vec();
            bytes.push(0);
            description.define(bytes.into_boxed_slice());
            description.set_align(1);
            module
                .define_data(data_id, &description)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            function_names.push(data_id);
        }

        // ADR-025 (P3.33): one static comma-separated label list per
        // distinct `ContractTrap` input-label set (the empty string
        // for a detail with no inputs), passed to
        // `yom_contract_trap_details` as a NUL-terminated string.
        let mut contract_detail_labels = HashMap::new();
        for (index, labels) in collect_contract_detail_label_sets(mir)
            .into_iter()
            .enumerate()
        {
            let data_id = module
                .declare_data(
                    &format!("yom_detail_labels_{index}"),
                    Linkage::Local,
                    false,
                    false,
                )
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            let mut description = DataDescription::new();
            let mut bytes = labels.as_bytes().to_vec();
            bytes.push(0);
            description.define(bytes.into_boxed_slice());
            description.set_align(1);
            module
                .define_data(data_id, &description)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            contract_detail_labels.insert(labels, data_id);
        }

        let mut descriptors = HashMap::new();
        let mut descriptor_types = Vec::new();
        collect_heap_types(mir, &mut descriptor_types);
        for (index, ty) in descriptor_types.into_iter().enumerate() {
            let Some(bytes) = descriptor_bytes(mir, ty)? else {
                continue;
            };
            let data_id = module
                .declare_data(&format!("yom_desc_{index}"), Linkage::Local, false, false)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            let mut description = DataDescription::new();
            description.define(bytes.into_boxed_slice());
            description.set_align(8);
            module
                .define_data(data_id, &description)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
            descriptors.insert(ty, data_id);
        }

        let (callbacks, callback_order) = declare_collection_callbacks(&mut module, target, mir)?;

        Ok(Self {
            module,
            target,
            mir,
            verified,
            sources,
            runtime,
            strings,
            contract_detail_labels,
            function_names,
            descriptors,
            callbacks,
            callback_order,
            function_ids,
            foreign_symbols: HashMap::new(),
            frame_slots: HashMap::new(),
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
            self.emit_function(function, func_id, Some(name_data), index)?;
        }
        for (index, test) in mir.tests.iter().enumerate() {
            let func_id = self.test_ids[index];
            self.emit_function(&test.function, func_id, None, mir.functions.len() + index)?;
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
                self.emit_entry_wrapper(main_id, Some(main.return_type), true)?;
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
                self.emit_entry_wrapper(test_id, None, false)?;
            }
            EntryPoint::None => {}
        }
        self.emit_collection_callbacks()?;
        Ok(())
    }

    fn emit_collection_callbacks(&mut self) -> Result<(), CodegenError> {
        for key in self.callback_order.clone() {
            let Some(callback) = self.callbacks.get(&key).cloned() else {
                continue;
            };
            let mut signature = self.module.make_signature();
            signature.call_conv = crate::call_conv_for_target(self.target);
            let param_count = if callback.kind == CollectionCallbackKind::Equals {
                2
            } else {
                1
            };
            for _ in 0..param_count {
                signature
                    .params
                    .push(cranelift_codegen::ir::AbiParam::new(types::I64));
            }
            signature
                .returns
                .push(cranelift_codegen::ir::AbiParam::new(types::I64));
            let mut context = self.module.make_context();
            context.func.signature = signature;
            let mut builder_context = FunctionBuilderContext::new();
            {
                let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
                let entry = builder.create_block();
                builder.switch_to_block(entry);
                builder.append_block_params_for_function_params(entry);
                let params = builder.block_params(entry).to_vec();
                let machine =
                    machine_type_for_target(self.target, callback.element).ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "collection callback element `{}` has no machine type",
                            callback.element
                        ))
                    })?;
                let load_slot = |builder: &mut FunctionBuilder, pointer: CraneliftValue| {
                    builder.ins().load(machine, MemFlagsData::new(), pointer, 0)
                };
                let mut values = Vec::with_capacity(param_count);
                values.push(load_slot(&mut builder, params[0]));
                if param_count == 2 {
                    values.push(load_slot(&mut builder, params[1]));
                }
                let callee_index = self
                    .mir
                    .functions
                    .iter()
                    .position(|function| function.symbol == Some(callback.target))
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "collection callback target symbol {} is missing",
                            callback.target
                        ))
                    })?;
                let callee_id = self.function_ids[callee_index];
                let callee_ref = self.module.declare_func_in_func(callee_id, builder.func);
                let call = builder.ins().call(callee_ref, &values);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "collection callback target symbol {} returned no value",
                        callback.target
                    ))
                })?;
                let raw = to_i64(&mut builder, result, false);
                builder.ins().return_(&[raw]);
                builder.seal_all_blocks();
                builder.finalize(self.target_config);
            }
            self.module
                .define_function(callback.func_id, &mut context)
                .map_err(|error| CodegenError::Module(error.to_string()))?;
        }
        Ok(())
    }

    fn emit_entry_wrapper(
        &mut self,
        callee_id: FuncId,
        callee_return: Option<Type>,
        capture_program_args: bool,
    ) -> Result<(), CodegenError> {
        let entry_id = declare_entry(&mut self.module, self.target)?;
        let signature = entry_signature(&self.module, self.target);
        let mut context = self.module.make_context();
        context.func.signature = signature;
        let mut builder_context = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut context.func, &mut builder_context);
            let entry = builder.create_block();
            builder.switch_to_block(entry);
            builder.append_block_params_for_function_params(entry);
            let entry_params = builder.block_params(entry).to_vec();
            let (argc, argv) = match entry_params.as_slice() {
                [argc, argv] => (*argc, *argv),
                _ => {
                    return Err(CodegenError::Unsupported(
                        "native entry wrapper must have `argc` and `argv` parameters".to_owned(),
                    ));
                }
            };
            // ADR-026 (Windows only): `yom_runtime_init()` is the FIRST
            // call in every generated main/test wrapper, before startup
            // capture, the callee or any I/O-capable runtime helper,
            // so CRT streams are in binary mode before translated I/O.
            // Declared lazily here so Linux objects and Windows library
            // objects (`EntryPoint::None`) carry no such import. Linux
            // wrappers declare no init import and go straight to capture.
            if self.target == Target::WindowsX86_64 {
                let target = self.target;
                let init_id = declare_runtime_init(&mut self.module, target)?;
                let init_ref = self.module.declare_func_in_func(init_id, builder.func);
                builder.ins().call(init_ref, &[]);
            }
            // ADR-029: snapshot the raw native arguments (excluding
            // argv[0], inside the runtime) before the callee runs, with
            // no decoding at startup. Main wrappers pass the OS
            // argc/argv through; test wrappers pass `(0, NULL)` so a
            // test entry always observes an empty argument list even
            // though its CRT entry point receives the usual argv[0].
            // Capture performs no I/O, so on Windows the binary-mode
            // stream initialization above still precedes translated I/O.
            let capture_id = declare_startup_capture(&mut self.module, self.target)?;
            let capture_ref = self.module.declare_func_in_func(capture_id, builder.func);
            let (mut capture_argc, mut capture_argv) = (argc, argv);
            if !capture_program_args {
                capture_argc = builder.ins().iconst(types::I32, 0);
                capture_argv = builder.ins().iconst(types::I64, 0);
            }
            builder
                .ins()
                .call(capture_ref, &[capture_argc, capture_argv]);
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
            // ADR-029: release the startup snapshot before the leak
            // check so its tracked allocations never count as a user
            // leak. A callee trap aborts without reaching here, under
            // the existing no-cleanup-on-abort policy.
            let release_id = declare_startup_release(&mut self.module, self.target)?;
            let release_ref = self.module.declare_func_in_func(release_id, builder.func);
            builder.ins().call(release_ref, &[]);
            let check_leaks = self
                .module
                .declare_func_in_func(self.runtime.check_leaks, builder.func);
            builder.ins().call(check_leaks, &[]);
            builder.ins().return_(&[exit_code]);
            builder.seal_all_blocks();
            builder.finalize(self.target_config);
        }
        self.module
            .define_function(entry_id, &mut context)
            .map_err(|error| CodegenError::Module(error.to_string()))
    }

    fn emit_function(
        &mut self,
        function: &MirFunction,
        func_id: FuncId,
        function_name_data: Option<DataId>,
        body_index: usize,
    ) -> Result<(), CodegenError> {
        let signature = signature_for_function(self.target, &self.module, function)?;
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

            // Defensively zero-initialize every local slot before parameter
            // binding so even unreachable/malformed verified MIR never feeds
            // uninitialized garbage to runtime helpers.
            let zero = builder.ins().iconst(types::I64, 0);
            for slot in &slots {
                builder.ins().stack_store(types::I64, zero, *slot, 0);
            }

            self.frame_slots.clear();
            let mut frame_order = Vec::new();
            for instruction in function.blocks.iter().flat_map(|b| &b.instructions) {
                if let InstructionKind::Call {
                    target: CallTarget::Foreign(id),
                    dest: Some(dest),
                    ..
                } = &instruction.kind
                    && self
                        .verified
                        .foreign_signature(*id)
                        .and_then(|s| s.detail_capacity())
                        .is_some()
                {
                    let (slot, _) = env_out_slot(&mut builder);
                    self.frame_slots.insert(*dest, slot);
                    frame_order.push(*dest);
                }
            }
            let mut releases = HashMap::<(usize, usize), Vec<LocalId>>::new();
            for &(block, gap, slot) in self.verified.frame_releases(body_index) {
                releases.entry((block, gap)).or_default().push(slot);
            }

            // `mut` parameters arrive as pointers to the caller's
            // local slot: copy the pointed-to value in now, remember
            // the pointer, and store back on every normal return (in
            // `emit_terminator`). All MIR locals occupy uniform
            // 8-byte slots, so the copy is a raw 8-byte load/store.
            let mut mut_ptr_slots: Vec<Option<StackSlot>> = vec![None; function.params.len()];
            for (param_index, (param, value)) in
                function.params.iter().zip(parameter_values).enumerate()
            {
                let Some(slot) = slots.get(param.index()) else {
                    return Err(CodegenError::Unsupported(format!(
                        "function `{}` parameter {param} is out of range",
                        function.name
                    )));
                };
                let is_mut = function
                    .locals
                    .get(param.index())
                    .is_some_and(|local| local.param_mode.is_exclusive());
                if is_mut {
                    let ptr_slot = builder.func.create_sized_stack_slot(
                        cranelift_codegen::ir::StackSlotData::new(
                            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ),
                    );
                    builder.ins().stack_store(types::I64, value, ptr_slot, 0);
                    mut_ptr_slots[param_index] = Some(ptr_slot);
                    let loaded = builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), value, 0);
                    builder.ins().stack_store(types::I64, loaded, *slot, 0);
                } else {
                    builder.ins().stack_store(types::I64, value, *slot, 0);
                }
            }

            for (block_index, block) in function.blocks.iter().enumerate() {
                if block_index != 0 {
                    builder.switch_to_block(block_map[block_index]);
                }
                for gap in 0..=block.instructions.len() {
                    if let Some(frames) = releases.get(&(block_index, gap)) {
                        for &dest in frames {
                            self.release_frame(&mut builder, dest)?;
                        }
                    }
                    if let Some(instruction) = block.instructions.get(gap) {
                        self.emit_instruction(&mut builder, function, instruction, &slots)?;
                    }
                }
                if matches!(block.terminator.kind, TerminatorKind::Return { .. }) {
                    for &dest in frame_order.iter().rev() {
                        self.release_frame(&mut builder, dest)?;
                    }
                }
                self.emit_terminator(
                    &mut builder,
                    function,
                    &block.terminator,
                    EmitTerminatorCtx {
                        slots: &slots,
                        mut_ptr_slots: &mut_ptr_slots,
                        block_map: &block_map,
                        function_name_data,
                    },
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
                if is_heap_type(ty) {
                    let cloned = self.emit_clone(builder, value, ty, span)?;
                    store_local(builder, *dest, slots, cloned)
                } else {
                    store_local(builder, *dest, slots, value)
                }
            }
            InstructionKind::Move { dest, source } => {
                let value = load_local_raw(builder, *source, slots)?;
                store_local(builder, *dest, slots, value)?;
                // Defensive: verified MIR never reads a moved-from local
                // again, but clearing its slot keeps any stale handle out
                // of the stack slot (P2.26/R2). No semantic change.
                if dest != source {
                    let zero = builder.ins().iconst(types::I64, 0);
                    store_local(builder, *source, slots, zero)?;
                }
                Ok(())
            }
            InstructionKind::MakeString { dest, value } => {
                let data_id = self.strings.get(value).copied().ok_or_else(|| {
                    CodegenError::Unsupported("string literal data was not interned".to_owned())
                })?;
                let global = self.module.declare_data_in_func(data_id, builder.func);
                let data_ptr = builder.ins().symbol_value(types::I64, global);
                let len = builder.ins().iconst(types::I64, value.len() as i64);
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let string_new = self
                    .module
                    .declare_func_in_func(self.runtime.string_new, builder.func);
                let call = builder
                    .ins()
                    .call(string_new, &[data_ptr, len, line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_string_new returned no value".to_owned())
                })?;
                store_local(builder, *dest, slots, result)
            }
            InstructionKind::Drop { local } => {
                let ty = local_type(function, *local)?;
                let value = load_local_raw(builder, *local, slots)?;
                // ADR-021: run the verified destruction hook first,
                // borrowing the live owner through the same slot-pointer
                // mutable-receiver ABI as an ordinary `mut self` call
                // (the descriptor drop below then releases the fields in
                // reverse order). Identity comes from the verified
                // metadata, never from the `close` spelling.
                if let Type::Struct(struct_symbol) = ty
                    && let Some(hook_symbol) = self
                        .mir
                        .structs
                        .iter()
                        .find(|structure| structure.symbol == struct_symbol)
                        .and_then(|structure| structure.destruction_hook)
                {
                    let hook_index = self
                        .mir
                        .functions
                        .iter()
                        .position(|candidate| candidate.symbol == Some(hook_symbol))
                        .ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "destruction hook symbol {hook_symbol} is absent"
                            ))
                        })?;
                    let slot = slots.get(local.index()).ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "drop local {local} is out of range in `{}`",
                            function.name
                        ))
                    })?;
                    let receiver_addr = builder.ins().stack_addr(types::I64, *slot, 0);
                    let hook_id = self.function_ids[hook_index];
                    let func_ref = self.module.declare_func_in_func(hook_id, builder.func);
                    builder.ins().call(func_ref, &[receiver_addr]);
                }
                self.emit_drop_value(builder, value, ty, span)
            }
            InstructionKind::StructAlloc {
                dest,
                struct_symbol,
            } => {
                let layout = self
                    .mir
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == *struct_symbol)
                    .map(|structure| structure.layout)
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing layout for struct symbol {struct_symbol}"
                        ))
                    })?;
                let ptr = self.emit_alloc(builder, layout, span)?;
                store_local(builder, *dest, slots, ptr)
            }
            InstructionKind::FieldLoad {
                dest,
                object,
                struct_symbol,
                field_index,
            } => {
                let field = self
                    .mir
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == *struct_symbol)
                    .and_then(|structure| structure.fields.get(*field_index))
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported("field load has unknown struct/field".to_owned())
                    })?;
                let object_ty = Type::Struct(*struct_symbol);
                let object_ptr = self.emit_operand(builder, object, object_ty, function, slots)?;
                let machine = machine_type_for_target(self.target, field.ty).ok_or_else(|| {
                    CodegenError::Unsupported(format!("unsupported field load type `{}`", field.ty))
                })?;
                let offset = field_offset(field.offset)?;
                let value = builder
                    .ins()
                    .load(machine, MemFlagsData::new(), object_ptr, offset);
                store_local(builder, *dest, slots, value)
            }
            InstructionKind::FieldStore {
                object,
                struct_symbol,
                field_index,
                value,
            } => {
                let field = self
                    .mir
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == *struct_symbol)
                    .and_then(|structure| structure.fields.get(*field_index))
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported("field store has unknown struct/field".to_owned())
                    })?;
                let object_ty = Type::Struct(*struct_symbol);
                let object_ptr = self.emit_operand(
                    builder,
                    &Operand::Local(*object),
                    object_ty,
                    function,
                    slots,
                )?;
                let offset = field_offset(field.offset)?;
                if is_heap_type(field.ty) {
                    let old =
                        builder
                            .ins()
                            .load(types::I64, MemFlagsData::new(), object_ptr, offset);
                    self.emit_drop_if_nonnull(builder, old, field.ty, span)?;
                }
                let new_value = self.emit_operand(builder, value, field.ty, function, slots)?;
                let _machine = machine_type_for_target(self.target, field.ty).ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "unsupported field store type `{}`",
                        field.ty
                    ))
                })?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), new_value, object_ptr, offset);
                Ok(())
            }
            InstructionKind::EnumAlloc {
                dest,
                enum_symbol,
                variant_index,
            } => {
                let enumeration = self
                    .mir
                    .enums
                    .iter()
                    .find(|enumeration| enumeration.symbol == *enum_symbol)
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing layout for enum symbol {enum_symbol}"
                        ))
                    })?;
                let discriminant = enumeration
                    .variants
                    .get(*variant_index)
                    .map(|variant| variant.discriminant)
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "enum allocation has unknown variant index {variant_index}"
                        ))
                    })?;
                let ptr = self.emit_alloc(builder, enumeration.layout, span)?;
                // Write the active variant's u32 discriminant tag at
                // offset 0 (little-endian on the supported target).
                let tag = builder.ins().iconst(types::I32, i64::from(discriminant));
                builder.ins().store(MemFlagsData::new(), tag, ptr, 0);
                store_local(builder, *dest, slots, ptr)
            }
            InstructionKind::EnumFieldStore {
                object,
                enum_symbol,
                variant_index,
                field_index,
                value,
            } => {
                let field = self
                    .mir
                    .enums
                    .iter()
                    .find(|enumeration| enumeration.symbol == *enum_symbol)
                    .and_then(|enumeration| enumeration.variants.get(*variant_index))
                    .and_then(|variant| variant.payload.get(*field_index))
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported(
                            "enum field store has unknown enum/variant/field".to_owned(),
                        )
                    })?;
                let object_ty = Type::Enum(*enum_symbol);
                let object_ptr = self.emit_operand(
                    builder,
                    &Operand::Local(*object),
                    object_ty,
                    function,
                    slots,
                )?;
                let offset = field_offset(field.offset)?;
                if is_heap_type(field.ty) {
                    let old =
                        builder
                            .ins()
                            .load(types::I64, MemFlagsData::new(), object_ptr, offset);
                    self.emit_drop_if_nonnull(builder, old, field.ty, span)?;
                }
                let new_value = self.emit_operand(builder, value, field.ty, function, slots)?;
                let _machine = machine_type_for_target(self.target, field.ty).ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "unsupported enum field store type `{}`",
                        field.ty
                    ))
                })?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), new_value, object_ptr, offset);
                Ok(())
            }
            InstructionKind::EnumUnpack {
                object,
                enum_symbol,
                variant_index,
                dests,
            } => {
                let enumeration = self
                    .mir
                    .enums
                    .iter()
                    .find(|enumeration| enumeration.symbol == *enum_symbol)
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing metadata for enum symbol {enum_symbol}"
                        ))
                    })?;
                let variant = enumeration.variants.get(*variant_index).ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "enum unpack has unknown variant index {variant_index}"
                    ))
                })?;
                let object_ty = Type::Enum(*enum_symbol);
                let object_ptr = self.emit_operand(
                    builder,
                    &Operand::Local(*object),
                    object_ty,
                    function,
                    slots,
                )?;
                // Transfer every payload field at its checked offset
                // (the shell's storage is freed without dropping the
                // transferred values, so handles move, never clone).
                for (dest, field) in dests.iter().zip(variant.payload.iter()) {
                    let machine =
                        machine_type_for_target(self.target, field.ty).ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "unsupported enum payload type `{}`",
                                field.ty
                            ))
                        })?;
                    let offset = field_offset(field.offset)?;
                    let value =
                        builder
                            .ins()
                            .load(machine, MemFlagsData::new(), object_ptr, offset);
                    store_local(builder, *dest, slots, value)?;
                }
                let free_fn = self
                    .module
                    .declare_func_in_func(self.runtime.free, builder.func);
                builder.ins().call(free_fn, &[object_ptr]);
                Ok(())
            }
            InstructionKind::ArrayAlloc {
                dest,
                element,
                length,
            } => {
                let layout = array_slot_layout(*element, *length).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid array storage layout: {error}"))
                })?;
                let ptr = self.emit_alloc(builder, layout, span)?;
                store_local(builder, *dest, slots, ptr)
            }
            InstructionKind::IndexLoad {
                dest,
                object,
                index,
                length,
            } => {
                let dest_ty = local_type(function, *dest)?;
                let (element_size, object_ty) = array_object_info(dest_ty, *length)?;
                let object_ptr = self.emit_operand(builder, object, object_ty, function, slots)?;
                let index_value =
                    self.emit_operand(builder, index, Type::int(), function, slots)?;
                let index_i64 = to_i64(builder, index_value, true);
                let out_of_bounds = builder.ins().icmp_imm_u(
                    IntCC::UnsignedGreaterThanOrEqual,
                    index_i64,
                    *length as i64,
                );
                self.guard_trap(builder, out_of_bounds, span, TrapKind::BoundsCheck)?;
                let elem_size = builder.ins().iconst(types::I64, element_size as i64);
                let offset = builder.ins().imul(index_i64, elem_size);
                let address = builder.ins().iadd(object_ptr, offset);
                let machine = machine_type_for_target(self.target, dest_ty).ok_or_else(|| {
                    CodegenError::Unsupported(format!("unsupported element type `{dest_ty}`"))
                })?;
                let value = builder.ins().load(machine, MemFlagsData::new(), address, 0);
                store_local(builder, *dest, slots, value)
            }
            InstructionKind::IndexStore {
                object,
                index,
                length,
                value,
            } => {
                let object_ty = local_type(function, *object)?;
                let element_ty = match object_ty {
                    Type::Array { element, .. } => element.to_type(),
                    _ => {
                        return Err(CodegenError::Unsupported(
                            "index store object is not an array".to_owned(),
                        ));
                    }
                };
                let element_size = slot_layout(element_ty)
                    .map_err(|error| {
                        CodegenError::Unsupported(format!(
                            "invalid array element storage layout for `{element_ty}`: {error}"
                        ))
                    })?
                    .size;
                let object_ptr = self.emit_operand(
                    builder,
                    &Operand::Local(*object),
                    object_ty,
                    function,
                    slots,
                )?;
                let index_value =
                    self.emit_operand(builder, index, Type::int(), function, slots)?;
                let index_i64 = to_i64(builder, index_value, true);
                let out_of_bounds = builder.ins().icmp_imm_u(
                    IntCC::UnsignedGreaterThanOrEqual,
                    index_i64,
                    *length as i64,
                );
                self.guard_trap(builder, out_of_bounds, span, TrapKind::BoundsCheck)?;
                let elem_size = builder.ins().iconst(types::I64, element_size as i64);
                let offset = builder.ins().imul(index_i64, elem_size);
                let address = builder.ins().iadd(object_ptr, offset);
                if is_heap_type(element_ty) {
                    let old = builder
                        .ins()
                        .load(types::I64, MemFlagsData::new(), address, 0);
                    self.emit_drop_if_nonnull(builder, old, element_ty, span)?;
                }
                let new_value = self.emit_operand(builder, value, element_ty, function, slots)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), new_value, address, 0);
                Ok(())
            }
            InstructionKind::Clone { dest, source } => {
                let ty = local_type(function, *dest)?;
                let value = self.emit_operand(builder, source, ty, function, slots)?;
                let cloned = if is_heap_type(ty) {
                    self.emit_clone(builder, value, ty, span)?
                } else {
                    value
                };
                store_local(builder, *dest, slots, cloned)
            }
            InstructionKind::Convert {
                source,
                destination,
                mode,
                operand,
                dest,
            } => {
                let input = self.emit_operand(
                    builder,
                    &Operand::Local(*operand),
                    Type::Primitive(*source),
                    function,
                    slots,
                )?;
                let machine = machine_type_for_target(self.target, Type::Primitive(*destination))
                    .ok_or_else(|| {
                    CodegenError::Unsupported("invalid conversion type".into())
                })?;
                let (scalar, valid, tag) = if source.is_float() || destination.is_float() {
                    float_conversion::prepare(builder, input, *source, *destination, machine)
                } else {
                    let signed = source.is_signed_integer();
                    let wide = to_i64(builder, input, signed);
                    let (lo, hi) = source.integer_range().expect("verified source");
                    let (min, max) = destination.integer_range().expect("verified destination");
                    let mut valid = builder.ins().iconst(types::I8, 1);
                    if lo < min {
                        valid = builder.ins().icmp_imm_s(
                            IntCC::SignedGreaterThanOrEqual,
                            wide,
                            min as i64,
                        );
                    }
                    if hi > max {
                        let cc = if signed {
                            IntCC::SignedLessThanOrEqual
                        } else {
                            IntCC::UnsignedLessThanOrEqual
                        };
                        let limit = builder.ins().iconst(types::I64, max as i64);
                        let upper = builder.ins().icmp(cc, wide, limit);
                        valid = builder.ins().band(valid, upper);
                    }
                    (wide, valid, builder.ins().iconst(types::I64, 0))
                };
                // Narrow or change integer sign only on a proven success path.
                let convert = |builder: &mut FunctionBuilder| {
                    if destination.is_float() || machine == types::I64 {
                        scalar
                    } else {
                        builder.ins().ireduce(machine, scalar)
                    }
                };
                if *mode == yom_types::ConversionMode::Total {
                    let value = convert(builder);
                    return store_local(builder, *dest, slots, value);
                }
                let shell =
                    mir_enum_for_type(self.mir, local_type(function, *dest)?, "conversion")?;
                let layout = shell.layout;
                let ok_offset = shell.variants[0].payload[0].offset;
                let err = &shell.variants[1].payload[0];
                let err_offset = err.offset;
                let error_layout = mir_enum_for_type(self.mir, err.ty, "conversion error")?.layout;
                let ok = builder.create_block();
                let fail = builder.create_block();
                let join = builder.create_block();
                builder.ins().brif(valid, ok, &[], fail, &[]);
                builder.switch_to_block(ok);
                let value = convert(builder);
                let result =
                    self.emit_result_with_payload(builder, layout, 0, ok_offset, value, span)?;
                store_local(builder, *dest, slots, result)?;
                builder.ins().jump(join, &[]);
                builder.switch_to_block(fail);
                let error = self.emit_error_shell(builder, error_layout, tag, span)?;
                let result =
                    self.emit_result_with_payload(builder, layout, 1, err_offset, error, span)?;
                store_local(builder, *dest, slots, result)?;
                builder.ins().jump(join, &[]);
                builder.switch_to_block(join);
                Ok(())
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
            InstructionKind::IterNext {
                dest,
                root,
                cursor,
                slot,
                found,
                source,
                mode,
            } => self.emit_iter_next(
                builder, function, *dest, *root, *cursor, *slot, *found, *source, *mode, span,
                slots,
            ),
            InstructionKind::IterWriteBack {
                value,
                root,
                slot,
                source,
            } => self.emit_iter_write_back(
                builder, function, *value, *root, *slot, *source, span, slots,
            ),
            // P3.02 borrow markers are representation only: emit no code.
            InstructionKind::Borrow { .. }
            | InstructionKind::BorrowMut { .. }
            | InstructionKind::EndBorrow { .. } => Ok(()),
            InstructionKind::Call { .. } => {
                self.emit_call(builder, function, instruction, slots, span)
            }
        }
    }

    fn emit_terminator(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        terminator: &Terminator,
        ctx: EmitTerminatorCtx<'_>,
    ) -> Result<(), CodegenError> {
        let EmitTerminatorCtx {
            slots,
            mut_ptr_slots,
            block_map,
            function_name_data,
        } = ctx;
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
                let return_value = match value {
                    Some(value) => Some(self.emit_operand(
                        builder,
                        value,
                        function.return_type,
                        function,
                        slots,
                    )?),
                    None => None,
                };
                // Store `mut` parameters back through the caller's
                // slot pointer on every normal return (traps abort
                // without store-back, matching the interpreter).
                for (index, param) in function.params.iter().enumerate() {
                    let Some(ptr_slot) = mut_ptr_slots.get(index).copied().flatten() else {
                        continue;
                    };
                    let ptr = builder
                        .ins()
                        .stack_load(types::I64, types::I64, ptr_slot, 0);
                    let final_value = load_local_raw(builder, *param, slots)?;
                    builder
                        .ins()
                        .store(MemFlagsData::new(), final_value, ptr, 0);
                }
                match return_value {
                    Some(value) => {
                        builder.ins().return_(&[value]);
                    }
                    None => {
                        builder.ins().return_(&[]);
                    }
                }
                Ok(())
            }
            TerminatorKind::EnumDispatch {
                object,
                enum_symbol,
                edges,
            } => {
                let enumeration = self
                    .mir
                    .enums
                    .iter()
                    .find(|enumeration| enumeration.symbol == *enum_symbol)
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing metadata for enum symbol {enum_symbol}"
                        ))
                    })?;
                let object_ty = Type::Enum(*enum_symbol);
                let object_ptr = self.emit_operand(builder, object, object_ty, function, slots)?;
                // The tag is the actual u32 discriminant at offset 0,
                // never a declaration index.
                let tag = builder
                    .ins()
                    .load(types::I32, MemFlagsData::new(), object_ptr, 0);
                if edges.is_empty() {
                    self.emit_runtime_trap(builder, terminator.span, TrapKind::Unreachable)?;
                    return Ok(());
                }
                let last = edges.len() - 1;
                for (index, edge) in edges.iter().enumerate() {
                    let discriminant = enumeration
                        .variants
                        .get(edge.variant_index)
                        .map(|variant| variant.discriminant)
                        .ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "enum dispatch has unknown variant index {}",
                                edge.variant_index
                            ))
                        })?;
                    let target = block_at(block_map, edge.target)?;
                    let equal =
                        builder
                            .ins()
                            .icmp_imm_s(IntCC::Equal, tag, i64::from(discriminant));
                    if index == last {
                        let trap_block = builder.create_block();
                        builder.ins().brif(equal, target, &[], trap_block, &[]);
                        builder.switch_to_block(trap_block);
                        self.emit_runtime_trap(builder, terminator.span, TrapKind::Unreachable)?;
                    } else {
                        let next = builder.create_block();
                        builder.ins().brif(equal, target, &[], next, &[]);
                        builder.switch_to_block(next);
                    }
                }
                Ok(())
            }
            TerminatorKind::ContractTrap {
                kind,
                left,
                right,
                operand_ty,
                inputs,
            } => self.emit_contract_trap_details(
                builder,
                terminator.span,
                *kind,
                function_name_data,
                function,
                slots,
                left,
                right,
                *operand_ty,
                inputs,
            ),
            TerminatorKind::Trap { kind } => {
                if contract_clause_code(*kind).is_some()
                    && !(matches!(kind, TrapKind::InvariantFailed) && function_name_data.is_none())
                {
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
                let machine = machine_type_for_target(self.target, expected).ok_or_else(|| {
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
                let machine = machine_type_for_target(self.target, expected).ok_or_else(|| {
                    CodegenError::Unsupported(format!("no machine type for `{expected}`"))
                })?;
                Ok(builder.ins().iconst(machine, *value))
            }
            (ConstValue::Uint(value), p) if p.is_unsigned_integer() => {
                let machine = machine_type_for_target(self.target, expected).ok_or_else(|| {
                    CodegenError::Unsupported(format!("no machine type for `{expected}`"))
                })?;
                Ok(builder.ins().iconst(machine, *value as i64))
            }
            (ConstValue::Float32(value), Primitive::F32) => Ok(builder.ins().f32const(*value)),
            (ConstValue::Float64(value), Primitive::F64 | Primitive::Float) => {
                Ok(builder.ins().f64const(*value))
            }
            (ConstValue::String(_), Primitive::String) => Err(CodegenError::Unsupported(
                "raw string constant in verified MIR; string literals must be lowered to \
                 owned MakeString handles"
                    .to_owned(),
            )),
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
        if primitive == Primitive::String && op == BinaryOp::Add {
            let (line, column) = trap_location(self.sources, span);
            let line_value = builder.ins().iconst(types::I64, line);
            let column_value = builder.ins().iconst(types::I64, column);
            let concat = self
                .module
                .declare_func_in_func(self.runtime.string_concat, builder.func);
            let call = builder
                .ins()
                .call(concat, &[left, right, line_value, column_value]);
            return builder.inst_results(call).first().copied().ok_or_else(|| {
                CodegenError::Unsupported("yom_string_concat returned no value".to_owned())
            });
        }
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
            let (symbol, cc) = match op {
                BinaryOp::Eq => (self.runtime.string_different, IntCC::Equal),
                BinaryOp::Ne => (self.runtime.string_different, IntCC::NotEqual),
                BinaryOp::Lt => (self.runtime.string_compare, IntCC::SignedLessThan),
                BinaryOp::Le => (self.runtime.string_compare, IntCC::SignedLessThanOrEqual),
                BinaryOp::Gt => (self.runtime.string_compare, IntCC::SignedGreaterThan),
                BinaryOp::Ge => (self.runtime.string_compare, IntCC::SignedGreaterThanOrEqual),
                _ => {
                    return Err(CodegenError::Unsupported(format!(
                        "operator {op:?} is not valid on strings"
                    )));
                }
            };
            let func_ref = self.module.declare_func_in_func(symbol, builder.func);
            let call = builder.ins().call(func_ref, &[left, right]);
            let Some(&result) = builder.inst_results(call).first() else {
                return Err(CodegenError::Unsupported(
                    "string comparison returned no result".to_owned(),
                ));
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
        instruction: &Instruction,
        slots: &[StackSlot],
        span: SourceSpan,
    ) -> Result<(), CodegenError> {
        let InstructionKind::Call { dest, target, args } = &instruction.kind else {
            return Err(CodegenError::Unsupported(
                "emit_call encountered a non-call instruction".to_owned(),
            ));
        };
        let dest = *dest;
        let target = *target;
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
                    Primitive::String => (self.runtime.print_string, value),
                    Primitive::Void | Primitive::Buffer => {
                        return Err(CodegenError::Unsupported(format!(
                            "`print` argument has unsupported type `{arg_ty}`"
                        )));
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
                    let param_local = callee
                        .params
                        .get(index)
                        .and_then(|param| callee.locals.get(param.index()))
                        .ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "call to `{}` has an out-of-range argument index",
                                callee.name
                            ))
                        })?;
                    if param_local.param_mode.is_exclusive() {
                        // Pass the address of the caller's argument
                        // slot; the callee copies in/out through it.
                        let Operand::Local(local) = arg else {
                            return Err(CodegenError::Unsupported(format!(
                                "mut argument to `{}` is not a local slot",
                                callee.name
                            )));
                        };
                        let Some(slot) = slots.get(local.index()) else {
                            return Err(CodegenError::Unsupported(format!(
                                "mut argument local {local} is out of range in `{}`",
                                function.name
                            )));
                        };
                        values.push(builder.ins().stack_addr(types::I64, *slot, 0));
                    } else {
                        values.push(self.emit_operand(
                            builder,
                            arg,
                            param_local.ty,
                            function,
                            slots,
                        )?);
                    }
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
            CallTarget::Foreign(operation) => {
                // ABI flavor comes only from the verified grant, not the operands.
                let signature = self
                    .verified
                    .foreign_signature(operation)
                    .ok_or_else(|| CodegenError::Unsupported("missing foreign grant".into()))?;
                let legacy = signature == yom_mir::ForeignSignature::LegacyCount;
                if args.len() != signature.params().len() {
                    return Err(CodegenError::Unsupported(format!(
                        "foreign call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let Some(dest_local) = dest else {
                    return Err(CodegenError::Unsupported(
                        "foreign call has no destination".to_owned(),
                    ));
                };
                let symbol = self.verified.foreign_symbol(operation).ok_or_else(|| {
                    CodegenError::Unsupported("missing foreign operation symbol".into())
                })?;
                let symbol = foreign_symbol_text(symbol, signature)?;
                let mut words = Vec::with_capacity(2 * args.len() + 3);
                for (arg, &param) in args.iter().zip(signature.params()) {
                    let value =
                        self.emit_operand(builder, arg, Type::primitive(param), function, slots)?;
                    if param == Primitive::Buffer {
                        let data = self
                            .module
                            .declare_func_in_func(self.runtime.buffer_data, builder.func);
                        let call = builder.ins().call(data, &[value]);
                        let data = *builder.inst_results(call).first().ok_or_else(|| {
                            CodegenError::Unsupported("missing buffer data".into())
                        })?;
                        if signature.detail_capacity().is_some() {
                            let (_, dummy) = env_out_slot(builder);
                            let empty = builder.ins().icmp_imm_s(IntCC::Equal, data, 0);
                            words.push(builder.ins().select(empty, dummy, data));
                        } else {
                            words.push(data);
                        }
                    } else {
                        words.push(value);
                    }
                    if matches!(param, Primitive::String | Primitive::Buffer) {
                        let len = if param == Primitive::String {
                            self.runtime.string_len
                        } else {
                            self.runtime.buffer_len
                        };
                        let len_fn = self.module.declare_func_in_func(len, builder.func);
                        let len_call = builder.ins().call(len_fn, &[value]);
                        words.push(*builder.inst_results(len_call).first().ok_or_else(|| {
                            CodegenError::Unsupported("missing native input length".into())
                        })?);
                    }
                }
                if signature.detail_capacity().is_some() {
                    return self.emit_frame_call(
                        builder, operation, signature, &symbol, dest_local, words, slots, span,
                    );
                }
                let shell = resolve_foreign_result_shell(
                    self.mir,
                    local_type(function, dest_local)?,
                    signature,
                )?;
                let out_slot = builder.func.create_sized_stack_slot(
                    cranelift_codegen::ir::StackSlotData::new(
                        cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ),
                );
                let scratch = if let Some(size) = signature.capacity() {
                    let data = self.emit_alloc(
                        builder,
                        Layout {
                            size: size as usize,
                            align: 1,
                        },
                        span,
                    )?;
                    let capacity = builder.ins().iconst(types::I64, i64::from(size));
                    words.extend([data, capacity]);
                    Some((data, capacity))
                } else {
                    None
                };
                let initial = builder
                    .ins()
                    .iconst(types::I64, if scratch.is_some() { -1 } else { 0 });
                builder.ins().stack_store(types::I64, initial, out_slot, 0);
                let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
                words.push(out_addr);
                let foreign_id = if let Some(id) = self.foreign_symbols.get(&symbol).copied() {
                    id
                } else {
                    let id = declare_foreign_import(
                        &mut self.module,
                        self.target,
                        &symbol,
                        words.len(),
                    )?;
                    self.foreign_symbols.insert(symbol.clone(), id);
                    id
                };
                let foreign_fn = self.module.declare_func_in_func(foreign_id, builder.func);
                let call = builder.ins().call(foreign_fn, &words);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "foreign symbol `{symbol}` returned no status"
                    ))
                })?;

                let count_check_block = builder.create_block();
                let status_one_block = builder.create_block();
                let ok_block = builder.create_block();
                let range_block = builder.create_block();
                let invalid_block = builder.create_block();
                let unexpected_block = builder.create_block();
                let continuation = builder.create_block();

                let is_ok = builder.ins().icmp_imm_s(IntCC::Equal, status, 0);
                builder
                    .ins()
                    .brif(is_ok, count_check_block, &[], status_one_block, &[]);
                builder.switch_to_block(status_one_block);
                if !legacy {
                    let other = builder.create_block();
                    let range = builder.ins().icmp_imm_s(IntCC::Equal, status, 2);
                    builder.ins().brif(range, range_block, &[], other, &[]);
                    builder.switch_to_block(other);
                }
                let is_one = builder.ins().icmp_imm_s(IntCC::Equal, status, 1);
                builder
                    .ins()
                    .brif(is_one, invalid_block, &[], unexpected_block, &[]);

                builder.switch_to_block(count_check_block);
                let raw_count = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let payload = if let Some((data, capacity)) = scratch {
                    let text = builder.ins().iconst(
                        types::I64,
                        i64::from(signature.result() == Primitive::String),
                    );
                    let (line, column) = env_call_location(builder, self.sources, span);
                    let copy = self
                        .module
                        .declare_func_in_func(self.runtime.foreign_copy, builder.func);
                    let call = builder
                        .ins()
                        .call(copy, &[data, raw_count, capacity, text, line, column]);
                    let owned = *builder
                        .inst_results(call)
                        .first()
                        .ok_or_else(|| CodegenError::Unsupported("missing native output".into()))?;
                    let valid = builder.ins().icmp_imm_s(IntCC::NotEqual, owned, 0);
                    builder
                        .ins()
                        .brif(valid, ok_block, &[], unexpected_block, &[]);
                    owned
                } else if legacy {
                    let too_big =
                        builder
                            .ins()
                            .icmp_imm_s(IntCC::UnsignedGreaterThan, raw_count, i64::MAX);
                    builder.ins().brif(too_big, range_block, &[], ok_block, &[]);
                    raw_count
                } else {
                    builder.ins().jump(ok_block, &[]);
                    raw_count
                };

                builder.switch_to_block(ok_block);
                let ok_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    payload,
                    span,
                )?;
                store_local(builder, dest_local, slots, ok_ptr)?;
                builder.ins().jump(continuation, &[]);

                builder.switch_to_block(range_block);
                let range_value = builder.ins().iconst(types::I64, 2);
                let range_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    range_value,
                    span,
                )?;
                store_local(builder, dest_local, slots, range_ptr)?;
                builder.ins().jump(continuation, &[]);

                builder.switch_to_block(invalid_block);
                let invalid_value = builder.ins().iconst(types::I64, 1);
                let invalid_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    invalid_value,
                    span,
                )?;
                store_local(builder, dest_local, slots, invalid_ptr)?;
                builder.ins().jump(continuation, &[]);

                builder.switch_to_block(unexpected_block);
                let unexpected_value = builder.ins().iconst(types::I64, 3);
                let unexpected_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    unexpected_value,
                    span,
                )?;
                store_local(builder, dest_local, slots, unexpected_ptr)?;
                builder.ins().jump(continuation, &[]);

                builder.switch_to_block(continuation);
                if let Some((data, _)) = scratch {
                    let free = self
                        .module
                        .declare_func_in_func(self.runtime.free, builder.func);
                    builder.ins().call(free, &[data]);
                }
                Ok(())
            }
            CallTarget::Env(op) => {
                // ADR-029 argument checkpoint: trusted private env
                // operations reached only through the verified
                // `std.env` wrapper identity. Emission is in
                // `emit_env_call`, keyed by the same `EnvOp`
                // descriptor table (`modes()`/`signature()`) the
                // front end and verifier use.
                self.emit_env_call(builder, function, op, dest, args, span, slots)
            }
            CallTarget::Collection {
                op,
                hash,
                equals,
                copy_a,
                copy_b,
            } => self.emit_collection_call(
                builder, function, dest, op, hash, equals, copy_a, copy_b, args, span, slots,
            ),
            CallTarget::DiscardResult => {
                // Acknowledgement only (ADR-019): the argument was
                // evaluated exactly once by preceding MIR instructions
                // as an ordinary read; emit nothing and leave the
                // named owner live for its normal drop.
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "`discard_result` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                if dest.is_some() {
                    return Err(CodegenError::Unsupported(
                        "`discard_result` returns void but call has a destination".to_owned(),
                    ));
                }
                Ok(())
            }
            CallTarget::AssertEqInt | CallTarget::AssertNeInt => {
                // Bundled `std.testing` assertions (ADR-027, P3.40):
                // both arguments were evaluated exactly once by
                // preceding MIR instructions as ordinary reads. The
                // runtime helper compares them, prints the
                // actual/expected detail to stdout and traps at the
                // caller's line/column on mismatch, and returns
                // normally when the check passes.
                if args.len() != 2 {
                    return Err(CodegenError::Unsupported(format!(
                        "testing assertion call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                if dest.is_some() {
                    return Err(CodegenError::Unsupported(
                        "testing assertion returns void but call has a destination".to_owned(),
                    ));
                }
                let actual = self.emit_operand(builder, &args[0], Type::int(), function, slots)?;
                let expected =
                    self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let invert = builder.ins().iconst(
                    types::I64,
                    i64::from(matches!(target, CallTarget::AssertNeInt)),
                );
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let assert_fn = self
                    .module
                    .declare_func_in_func(self.runtime.assert_int, builder.func);
                builder.ins().call(
                    assert_fn,
                    &[actual, expected, invert, line_value, column_value],
                );
                Ok(())
            }
            CallTarget::Convert(_) => Err(CodegenError::Unsupported("unlowered conversion".into())),
            CallTarget::Clone => {
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "clone without argument".to_owned(),
                    ));
                };
                let arg_ty = operand_type(function, arg)?;
                let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                let cloned = self.emit_clone(builder, value, arg_ty, span)?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, cloned)?;
                }
                Ok(())
            }
            CallTarget::BufferNew => {
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let new_fn = self
                    .module
                    .declare_func_in_func(self.runtime.buffer_new, builder.func);
                let call = builder.ins().call(new_fn, &[line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_buffer_new returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::BufferPush => {
                if args.len() != 2 {
                    return Err(CodegenError::Unsupported(
                        "buffer_push expects 2 arguments".to_owned(),
                    ));
                }
                let buffer = self.emit_operand(
                    builder,
                    &args[0],
                    Type::primitive(Primitive::Buffer),
                    function,
                    slots,
                )?;
                let value = self.emit_operand(
                    builder,
                    &args[1],
                    Type::primitive(Primitive::U8),
                    function,
                    slots,
                )?;
                let value_i64 = to_i64(builder, value, false);
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let push_fn = self
                    .module
                    .declare_func_in_func(self.runtime.buffer_push, builder.func);
                builder
                    .ins()
                    .call(push_fn, &[buffer, value_i64, line_value, column_value]);
                Ok(())
            }
            CallTarget::BufferGet => {
                if args.len() != 2 {
                    return Err(CodegenError::Unsupported(
                        "buffer_get expects 2 arguments".to_owned(),
                    ));
                }
                let buffer = self.emit_operand(
                    builder,
                    &args[0],
                    Type::primitive(Primitive::Buffer),
                    function,
                    slots,
                )?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let get_fn = self
                    .module
                    .declare_func_in_func(self.runtime.buffer_get, builder.func);
                let call = builder
                    .ins()
                    .call(get_fn, &[buffer, index, line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_buffer_get returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::DecodeUtf8 | CallTarget::EncodeUtf8 => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "UTF-8 conversion in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let (input, operation) = if matches!(target, CallTarget::DecodeUtf8) {
                    (Primitive::Buffer, self.runtime.decode_utf8)
                } else {
                    (Primitive::String, self.runtime.encode_utf8)
                };
                let value =
                    self.emit_operand(builder, &args[0], Type::primitive(input), function, slots)?;
                let (line, column) = trap_location(self.sources, span);
                let line = builder.ins().iconst(types::I64, line);
                let column = builder.ins().iconst(types::I64, column);
                let convert = self.module.declare_func_in_func(operation, builder.func);
                let call = builder.ins().call(convert, &[value, line, column]);
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, builder.inst_results(call)[0])?;
                }
                Ok(())
            }
            CallTarget::BufferLen => {
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "buffer_len requires an argument".to_owned(),
                    ));
                };
                let buffer = self.emit_operand(
                    builder,
                    arg,
                    Type::primitive(Primitive::Buffer),
                    function,
                    slots,
                )?;
                let len_fn = self
                    .module
                    .declare_func_in_func(self.runtime.buffer_len, builder.func);
                let call = builder.ins().call(len_fn, &[buffer]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_buffer_len returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::WriteStdout | CallTarget::WriteStderr => {
                if args.len() != 1 {
                    return Err(CodegenError::Unsupported(format!(
                        "stream write in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let text = self.emit_operand(
                    builder,
                    &args[0],
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let diagnostic = i64::from(matches!(target, CallTarget::WriteStderr));
                let stream = builder.ins().iconst(types::I64, diagnostic);
                let write = self
                    .module
                    .declare_func_in_func(self.runtime.write_stream, builder.func);
                let call = builder.ins().call(write, &[text, stream]);
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, builder.inst_results(call)[0])?;
                }
                Ok(())
            }
            CallTarget::StringLen => {
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "string_len requires an argument".to_owned(),
                    ));
                };
                let string = self.emit_operand(
                    builder,
                    arg,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let len_fn = self
                    .module
                    .declare_func_in_func(self.runtime.string_len, builder.func);
                let call = builder.ins().call(len_fn, &[string]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_string_len returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::HashValue => {
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "primitive hash requires an argument".to_owned(),
                    ));
                };
                let arg_ty = operand_type(function, arg)?;
                let Some(primitive) = arg_ty.as_primitive() else {
                    return Err(CodegenError::Unsupported(format!(
                        "`hash` argument has invalid type `{arg_ty}`"
                    )));
                };
                let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                let (hash_fn, argument) = match primitive {
                    Primitive::String => (self.runtime.hash_string, value),
                    Primitive::Bool => (self.runtime.hash_int, to_i64(builder, value, false)),
                    Primitive::I8
                    | Primitive::I16
                    | Primitive::I32
                    | Primitive::I64
                    | Primitive::Int => (self.runtime.hash_int, to_i64(builder, value, true)),
                    Primitive::U8
                    | Primitive::U16
                    | Primitive::U32
                    | Primitive::U64
                    | Primitive::Usize => (self.runtime.hash_int, to_i64(builder, value, false)),
                    Primitive::F32
                    | Primitive::F64
                    | Primitive::Float
                    | Primitive::Void
                    | Primitive::Buffer => {
                        return Err(CodegenError::Unsupported(format!(
                            "`hash` argument has unsupported type `{arg_ty}`"
                        )));
                    }
                };
                let hash_ref = self.module.declare_func_in_func(hash_fn, builder.func);
                let call = builder.ins().call(hash_ref, &[argument]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("primitive hash returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::ArrayLen => {
                // The array argument was already evaluated exactly
                // once by the preceding MIR instructions (including
                // any bounds-checked projections); only its static
                // element count is needed here.
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "len requires an argument".to_owned(),
                    ));
                };
                let arg_ty = operand_type(function, arg)?;
                let Type::Array { length, .. } = arg_ty else {
                    return Err(CodegenError::Unsupported(format!(
                        "`len` argument has invalid type `{arg_ty}`"
                    )));
                };
                if let Some(dest) = dest {
                    let value = builder.ins().iconst(types::I64, length as i64);
                    store_local(builder, dest, slots, value)?;
                }
                Ok(())
            }
            CallTarget::IntToString => {
                let Some(arg) = args.first() else {
                    return Err(CodegenError::Unsupported(
                        "to_string requires an argument".to_owned(),
                    ));
                };
                let arg_ty = operand_type(function, arg)?;
                let Some(primitive) = arg_ty.as_primitive() else {
                    return Err(CodegenError::Unsupported(format!(
                        "`to_string` argument has invalid type `{arg_ty}`"
                    )));
                };
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let (func_id, argument) = match primitive {
                    Primitive::String => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        (self.runtime.string_clone, value)
                    }
                    Primitive::Bool => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        (self.runtime.bool_to_string, to_i64(builder, value, false))
                    }
                    Primitive::I8
                    | Primitive::I16
                    | Primitive::I32
                    | Primitive::Int
                    | Primitive::I64 => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        (self.runtime.int_to_string, to_i64(builder, value, true))
                    }
                    Primitive::U8
                    | Primitive::U16
                    | Primitive::U32
                    | Primitive::U64
                    | Primitive::Usize => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        (self.runtime.uint_to_string, to_i64(builder, value, false))
                    }
                    Primitive::F32 => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        let wide = builder.ins().fpromote(types::F64, value);
                        (self.runtime.f64_to_string, wide)
                    }
                    Primitive::F64 | Primitive::Float => {
                        let value = self.emit_operand(builder, arg, arg_ty, function, slots)?;
                        (self.runtime.f64_to_string, value)
                    }
                    Primitive::Void | Primitive::Buffer => {
                        return Err(CodegenError::Unsupported(format!(
                            "`to_string` argument has unsupported type `{arg_ty}`"
                        )));
                    }
                };
                let to_string_fn = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder
                    .ins()
                    .call(to_string_fn, &[argument, line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("to_string helper returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::MonotonicNs => {
                // Trusted private clock read (P3.40):
                // `yom_monotonic_ns(line, column)` returns int64
                // nanoseconds from the portable monotonic origin
                // and traps on range overflow or clock failure.
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "`__monotonic_ns` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let clock_fn = self
                    .module
                    .declare_func_in_func(self.runtime.monotonic_ns, builder.func);
                let call = builder.ins().call(clock_fn, &[line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_monotonic_ns returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::UnixNs => {
                // Trusted private clock read (P3.40):
                // `yom_unix_ns(line, column)` returns int64
                // nanoseconds since the Unix epoch and traps on
                // range overflow or clock failure.
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "`__unix_ns` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let clock_fn = self
                    .module
                    .declare_func_in_func(self.runtime.unix_ns, builder.func);
                let call = builder.ins().call(clock_fn, &[line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_unix_ns returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::ReadLine => {
                // Trusted private operation (ADR-020): `yom_read_line`
                // flushes stdout, then returns -1 with an owned string
                // through the out slot, or an `InputError` tag with a
                // null out slot. Build the ordinary `Result` enum from
                // that status: Ok stores the string payload, Err
                // stores a fresh `InputError` enum carrying the tag as
                // its discriminant.
                let Some(dest_local) = dest else {
                    return Err(CodegenError::Unsupported(
                        "`__read_line` call has no destination".to_owned(),
                    ));
                };
                if !args.is_empty() {
                    return Err(CodegenError::Unsupported(format!(
                        "`__read_line` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let out_slot = builder.func.create_sized_stack_slot(
                    cranelift_codegen::ir::StackSlotData::new(
                        cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ),
                );
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(types::I64, zero, out_slot, 0);
                let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
                let read_fn = self
                    .module
                    .declare_func_in_func(self.runtime.read_line, builder.func);
                let call = builder
                    .ins()
                    .call(read_fn, &[out_addr, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_read_line returned no value".to_owned())
                })?;
                let dest_ty = local_type(function, dest_local)?;
                let Type::Enum(result_symbol) = dest_ty else {
                    return Err(CodegenError::Unsupported(format!(
                        "`__read_line` destination type `{dest_ty}` is not a Result"
                    )));
                };
                let result_info = self
                    .mir
                    .enums
                    .iter()
                    .find(|info| info.symbol == result_symbol)
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing metadata for result enum {result_symbol}"
                        ))
                    })?;
                let variant_named = |name: &str| {
                    result_info
                        .variants
                        .iter()
                        .find(|variant| variant.name == name)
                        .cloned()
                        .ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "result enum `{}` has no `{name}` variant",
                                result_info.name
                            ))
                        })
                };
                let ok_variant = variant_named("Ok")?;
                let err_variant = variant_named("Err")?;
                let ok_field = ok_variant.payload.first().cloned().ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__read_line` result `Ok` variant has no payload".to_owned(),
                    )
                })?;
                let err_field = err_variant.payload.first().cloned().ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__read_line` result `Err` variant has no payload".to_owned(),
                    )
                })?;
                let Type::Enum(input_symbol) = err_field.ty else {
                    return Err(CodegenError::Unsupported(format!(
                        "`__read_line` error payload type `{}` is not an enum",
                        err_field.ty
                    )));
                };
                let input_info = self
                    .mir
                    .enums
                    .iter()
                    .find(|info| info.symbol == input_symbol)
                    .cloned()
                    .ok_or_else(|| {
                        CodegenError::Unsupported(format!(
                            "missing metadata for input error enum {input_symbol}"
                        ))
                    })?;
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_ok = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_ok, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let ok_ptr = self.emit_alloc(builder, result_info.layout, span)?;
                let ok_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(ok_variant.discriminant));
                builder.ins().store(MemFlagsData::new(), ok_tag, ok_ptr, 0);
                let string_ptr = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let ok_offset = field_offset(ok_field.offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), string_ptr, ok_ptr, ok_offset);
                store_local(builder, dest_local, slots, ok_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let input_ptr = self.emit_alloc(builder, input_info.layout, span)?;
                // The runtime returns the `InputError` tag, which is
                // the variant discriminant itself (tags 0-5).
                let input_tag = builder.ins().ireduce(types::I32, status);
                builder
                    .ins()
                    .store(MemFlagsData::new(), input_tag, input_ptr, 0);
                let err_ptr = self.emit_alloc(builder, result_info.layout, span)?;
                let err_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(err_variant.discriminant));
                builder
                    .ins()
                    .store(MemFlagsData::new(), err_tag, err_ptr, 0);
                let err_offset = field_offset(err_field.offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), input_ptr, err_ptr, err_offset);
                store_local(builder, dest_local, slots, err_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            CallTarget::StringByteAt => {
                if args.len() != 2 {
                    return Err(CodegenError::Unsupported(format!(
                        "`__byte_at` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let string_ptr = self.emit_operand(
                    builder,
                    &args[0],
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let byte_fn = self
                    .module
                    .declare_func_in_func(self.runtime.string_byte_at, builder.func);
                let call = builder
                    .ins()
                    .call(byte_fn, &[string_ptr, index, line_value, column_value]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_string_byte_at returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::StringSlice => {
                if args.len() != 3 {
                    return Err(CodegenError::Unsupported(format!(
                        "`__slice` call in `{}` has {} arguments",
                        function.name,
                        args.len()
                    )));
                }
                let string_ptr = self.emit_operand(
                    builder,
                    &args[0],
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let start = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let end = self.emit_operand(builder, &args[2], Type::int(), function, slots)?;
                let (line, column) = trap_location(self.sources, span);
                let line_value = builder.ins().iconst(types::I64, line);
                let column_value = builder.ins().iconst(types::I64, column);
                let slice_fn = self
                    .module
                    .declare_func_in_func(self.runtime.string_slice, builder.func);
                let call = builder.ins().call(
                    slice_fn,
                    &[string_ptr, start, end, line_value, column_value],
                );
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_string_slice returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
            CallTarget::AllocCount | CallTarget::FreeCount | CallTarget::LiveAllocations => {
                let func_id = match target {
                    CallTarget::AllocCount => self.runtime.alloc_count,
                    CallTarget::FreeCount => self.runtime.free_count,
                    CallTarget::LiveAllocations => self.runtime.live_allocations,
                    _ => unreachable!(),
                };
                let func_ref = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder.ins().call(func_ref, &[]);
                let result = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("memory counter returned no value".to_owned())
                })?;
                if let Some(dest) = dest {
                    store_local(builder, dest, slots, result)?;
                }
                Ok(())
            }
        }
    }

    /// Emits one trusted OS operation (ADR-029) to its runtime
    /// helper (see `abi::env_runtime_symbol`).
    ///
    /// Arity, modes and destination presence are validated against
    /// the single `yom-types` descriptor (`op.modes()` /
    /// `op.signature(span)`) before any instruction is emitted, and
    /// each operand/destination local is checked against the
    /// operation's concrete MIR type. `Args` and `At` build the
    /// verified enum shells in generated code, transferring the
    /// owned handle exactly once: a NULL startup handle is exactly
    /// `Err(EnvError.InvalidText)` and a NULL `at` result is exactly
    /// `None`; no NULL handle ever becomes a Yom value. `Append`
    /// passes the `Arguments` handle *value* (never its slot
    /// address, despite the `mut` mode) and the owned string, which
    /// the runtime takes ownership of without clone or free, so the
    /// emptied source slot is cleared defensively and the list
    /// slot is left live for its normal drop.
    ///
    /// The production adapters (P5.11/P5.13) pass only borrowed
    /// read-only strings, which stay live in their slots for their
    /// normal drop, and build their verified shells from the
    /// private `i64` status: `-1` success, `-2` absent (lookup
    /// only), otherwise the exact nonnegative error tag, which the
    /// shell resolver has verified is the discriminant of the
    /// same-named canonical error variant. `Get` success therefore
    /// nests a fresh `Option` shell (`Some` of the newly owned
    /// string from the out slot, or unit `None` on absence) inside
    /// the `Ok` result shell, an empty present value is `Some("")`
    /// rather than absence because the branch keys on the status
    /// and never on the handle, and `WriteText` success stores
    /// only the unit `Ok` tag of `Result[void, FileError]`.
    ///
    /// The production JSON operations (ADR-030) follow the same
    /// discipline with read-only borrowed operands that stay live
    /// for their normal drop: shells are resolved and operands
    /// type-checked before any host call, every out slot is
    /// pre-zeroed, `parse` stores its detail offset only for
    /// error tags 0-5 at the checked payload offset,
    /// `field`/`at` branch on the present flag (never on the
    /// handle) so a present JSON null stays distinct from
    /// absence, `as_bool` reduces its `i64` output to the `bool`
    /// payload width, and `is_null` compares its `i64` result
    /// with zero.
    ///
    /// The production process operations (P5.14) are likewise
    /// all-read with operands borrowed for the call only and
    /// never moved or cleared, but they follow the `i32` C ABI:
    /// the run family (`run`, `run_with_limit`, `run_streamed`)
    /// shares `emit_process_run_call` and carries no `L, C`
    /// pair (`run_with_limit` inserts the caller's `i64`
    /// per-stream budget before the out slot, with no ceiling
    /// imposed here), storing the fresh sealed handle from its
    /// pre-zeroed out slot in the `Ok` shell on the `-1` status
    /// and the exact nonnegative `ProcessError` tag in the
    /// `Err` shell otherwise (the `i32` status is sign-extended
    /// to the `i64` shape the shared error-shell helper
    /// consumes), the stream reads carry `(output, L, C)` and
    /// store the fresh independent buffer returned directly, and
    /// `status` branches on the `i32` termination tag — `0`
    /// builds `Exited(detail)` and `1` builds `Signaled(detail)`
    /// at the checked payload offsets of the verified
    /// `Termination` shell, any other tag trapping as
    /// unreachable rather than materializing a wrong variant.
    ///
    /// The interactive child operations (ADR-031) follow the
    /// same `i32` discipline with one decisive difference: the
    /// `mut child` operands of `pump`, `close_stdin`, `finish`
    /// and `cancel` pass the child handle *value* loaded from
    /// its slot, never the slot address (every pointer is a
    /// handle value except explicit outputs; like `Append`, the
    /// exclusive mode borrows the slot in Yom while the C ABI
    /// receives the child itself), and the child slot stays
    /// live for its normal `yom_child_drop`. `spawn` shares the
    /// run family emission with a `Child` `Ok` shell; `pump`
    /// pre-zeroes its `i64 *` accepted-count out slot and stores
    /// it only on the `-1` status; the chunk copies are the only
    /// operations carrying `(child, L, C)`; the predicates
    /// reduce their `i32` 0/1 result by comparison with zero;
    /// `close_stdin` success is the unit `Ok` of
    /// `Result[void, ProcessError]`; and `finish`/`cancel`
    /// branch on the `i32 *` kind tag (`0`/`1`) over the
    /// `i64 *` detail, exactly like `status`, nested in the
    /// verified `Ok(Termination)` shell. All out slots are
    /// pre-zeroed and read only on the success branch, so a
    /// cleared handle/count/tag never becomes a Yom value.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_env_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        op: EnvOp,
        dest: Option<LocalId>,
        args: &[Operand],
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        validate_env_call(op, span, args.len(), dest.is_some())?;
        let env_arg = |index: usize| -> Result<&Operand, CodegenError> {
            args.get(index).ok_or_else(|| {
                CodegenError::Unsupported(format!(
                    "env operation `{}` is missing argument {index}",
                    crate::abi::env_runtime_symbol(op)
                ))
            })
        };
        let check_operand = |index: usize, expected: Type| -> Result<(), CodegenError> {
            let actual = operand_type(function, env_arg(index)?)?;
            if actual == expected {
                Ok(())
            } else {
                Err(CodegenError::Unsupported(format!(
                    "env operation `{}` argument {index} has type `{actual}`, expected `{expected}`",
                    crate::abi::env_runtime_symbol(op)
                )))
            }
        };
        match op {
            EnvOp::Args => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__env_args` call has no destination".to_owned())
                })?;
                let shell = resolve_env_args_shell(self.mir, local_type(function, dest_local)?)?;
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let from_startup = self
                    .module
                    .declare_func_in_func(self.runtime.arguments_from_startup, builder.func);
                let call = builder
                    .ins()
                    .call(from_startup, &[line_value, column_value]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported(
                        "yom_arguments_from_startup returned no value".to_owned(),
                    )
                })?;
                // NULL is the one invalid-text outcome: the runtime
                // validates the whole raw snapshot first, so no
                // partial list exists on that path.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_null = builder.ins().icmp_imm_s(IntCC::Equal, handle, 0);
                builder
                    .ins()
                    .brif(is_null, failure_block, &[], success_block, &[]);
                builder.switch_to_block(success_block);
                let ok_ptr = self.emit_alloc(builder, shell.result_layout, span)?;
                let ok_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(shell.ok_discriminant));
                builder.ins().store(MemFlagsData::new(), ok_tag, ok_ptr, 0);
                let ok_offset = field_offset(shell.ok_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), handle, ok_ptr, ok_offset);
                store_local(builder, dest_local, slots, ok_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let env_ptr = self.emit_alloc(builder, shell.env_error_layout, span)?;
                let env_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(shell.invalid_text_discriminant));
                builder
                    .ins()
                    .store(MemFlagsData::new(), env_tag, env_ptr, 0);
                let err_ptr = self.emit_alloc(builder, shell.result_layout, span)?;
                let err_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(shell.err_discriminant));
                builder
                    .ins()
                    .store(MemFlagsData::new(), err_tag, err_ptr, 0);
                let err_offset = field_offset(shell.err_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), env_ptr, err_ptr, err_offset);
                store_local(builder, dest_local, slots, err_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::EmptyArgs => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__env_empty_args` call has no destination".to_owned(),
                    )
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::Arguments {
                    return Err(CodegenError::Unsupported(format!(
                        "`__env_empty_args` destination `{dest_ty}` is not `Arguments`"
                    )));
                }
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let new_fn = self
                    .module
                    .declare_func_in_func(self.runtime.arguments_new, builder.func);
                let call = builder.ins().call(new_fn, &[line_value, column_value]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_arguments_new returned no value".to_owned())
                })?;
                store_local(builder, dest_local, slots, handle)
            }
            EnvOp::Append => {
                check_operand(0, Type::Arguments)?;
                check_operand(1, Type::primitive(Primitive::String))?;
                let arguments =
                    self.emit_operand(builder, env_arg(0)?, Type::Arguments, function, slots)?;
                let value = self.emit_operand(
                    builder,
                    env_arg(1)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let append_fn = self
                    .module
                    .declare_func_in_func(self.runtime.arguments_append, builder.func);
                builder
                    .ins()
                    .call(append_fn, &[arguments, value, line_value, column_value]);
                // The string moved into the list: retire its slot so
                // no stale handle survives in the stack slot (the
                // list itself stays live and is dropped normally).
                if let Operand::Local(local) = env_arg(1)? {
                    let zero = builder.ins().iconst(types::I64, 0);
                    store_local(builder, *local, slots, zero)?;
                }
                Ok(())
            }
            EnvOp::Count => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__env_count` call has no destination".to_owned())
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::int() {
                    return Err(CodegenError::Unsupported(format!(
                        "`__env_count` destination `{dest_ty}` is not `int`"
                    )));
                }
                check_operand(0, Type::Arguments)?;
                let arguments =
                    self.emit_operand(builder, env_arg(0)?, Type::Arguments, function, slots)?;
                let count_fn = self
                    .module
                    .declare_func_in_func(self.runtime.arguments_count, builder.func);
                let call = builder.ins().call(count_fn, &[arguments]);
                let count = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_arguments_count returned no value".to_owned())
                })?;
                store_local(builder, dest_local, slots, count)
            }
            EnvOp::At => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__env_at` call has no destination".to_owned())
                })?;
                let shell = resolve_env_at_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::Arguments)?;
                check_operand(1, Type::int())?;
                let arguments =
                    self.emit_operand(builder, env_arg(0)?, Type::Arguments, function, slots)?;
                let index =
                    self.emit_operand(builder, env_arg(1)?, Type::int(), function, slots)?;
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let at_fn = self
                    .module
                    .declare_func_in_func(self.runtime.arguments_at, builder.func);
                let call = builder
                    .ins()
                    .call(at_fn, &[arguments, index, line_value, column_value]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_arguments_at returned no value".to_owned())
                })?;
                // NULL is absence (negative or past-end index); any
                // hit — including the empty string — is a fresh owned
                // string that outlives the list.
                let some_block = builder.create_block();
                let none_block = builder.create_block();
                let continuation = builder.create_block();
                let is_null = builder.ins().icmp_imm_s(IntCC::Equal, handle, 0);
                builder
                    .ins()
                    .brif(is_null, none_block, &[], some_block, &[]);
                builder.switch_to_block(some_block);
                let some_ptr = self.emit_alloc(builder, shell.option_layout, span)?;
                let some_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(shell.some_discriminant));
                builder
                    .ins()
                    .store(MemFlagsData::new(), some_tag, some_ptr, 0);
                let some_offset = field_offset(shell.some_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), handle, some_ptr, some_offset);
                store_local(builder, dest_local, slots, some_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(none_block);
                let none_ptr = self.emit_alloc(builder, shell.option_layout, span)?;
                let none_tag = builder
                    .ins()
                    .iconst(types::I32, i64::from(shell.none_discriminant));
                builder
                    .ins()
                    .store(MemFlagsData::new(), none_tag, none_ptr, 0);
                store_local(builder, dest_local, slots, none_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::Get => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__env_get` call has no destination".to_owned())
                })?;
                let shell = resolve_env_get_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::primitive(Primitive::String))?;
                let name = self.emit_operand(
                    builder,
                    env_arg(0)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                // The name is borrowed for the call only; its slot
                // stays live for its normal drop.
                let (out_slot, out_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let get_fn = self
                    .module
                    .declare_func_in_func(self.runtime.env_get, builder.func);
                let call = builder
                    .ins()
                    .call(get_fn, &[name, out_addr, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_env_get returned no value".to_owned())
                })?;
                // Private status: -1 present (the out slot holds the
                // newly owned string, possibly empty), -2 absent
                // (the runtime cleared the out slot), otherwise the
                // exact nonnegative `EnvError` tag. Branching on the
                // status, never on the handle, keeps a present empty
                // value distinct from absence, and no cleared NULL
                // out slot ever becomes a Yom string.
                let present_block = builder.create_block();
                let absent_check_block = builder.create_block();
                let absent_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_present = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_present, present_block, &[], absent_check_block, &[]);
                builder.switch_to_block(absent_check_block);
                let is_absent = builder.ins().icmp_imm_s(IntCC::Equal, status, -2);
                builder
                    .ins()
                    .brif(is_absent, absent_block, &[], failure_block, &[]);
                builder.switch_to_block(present_block);
                let string_ptr = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let option_ptr = self.emit_tagged_shell(
                    builder,
                    shell.option_layout,
                    shell.some_discriminant,
                    span,
                )?;
                let some_offset = field_offset(shell.some_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), string_ptr, option_ptr, some_offset);
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    span,
                )?;
                let ok_offset = field_offset(shell.ok_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), option_ptr, result_ptr, ok_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(absent_block);
                let option_ptr = self.emit_tagged_shell(
                    builder,
                    shell.option_layout,
                    shell.none_discriminant,
                    span,
                )?;
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    span,
                )?;
                let ok_offset = field_offset(shell.ok_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), option_ptr, result_ptr, ok_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.env_error_layout, status, span)?;
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    span,
                )?;
                let err_offset = field_offset(shell.err_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), error_ptr, result_ptr, err_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::BufferStore
            | EnvOp::BufferReserve
            | EnvOp::BufferAppendRange
            | EnvOp::BufferCopyWithin => {
                let helper = match op {
                    EnvOp::BufferStore => self.runtime.buffer_store,
                    EnvOp::BufferReserve => self.runtime.buffer_reserve,
                    EnvOp::BufferAppendRange => self.runtime.buffer_append_range,
                    EnvOp::BufferCopyWithin => self.runtime.buffer_copy_within,
                    _ => unreachable!(),
                };
                let mut operands = Vec::new();
                for (i, ty) in op.signature(span).params.into_iter().enumerate() {
                    let yom_types::CanonicalType::Primitive(p) = ty else {
                        return Err(CodegenError::Unsupported(
                            "invalid buffer operation descriptor".into(),
                        ));
                    };
                    check_operand(i, Type::primitive(p))?;
                    let value = self.emit_operand(
                        builder,
                        env_arg(i)?,
                        Type::primitive(p),
                        function,
                        slots,
                    )?;
                    operands.push(if p == Primitive::U8 {
                        to_i64(builder, value, false)
                    } else {
                        value
                    });
                }
                let (line, column) = env_call_location(builder, self.sources, span);
                operands.extend([line, column]);
                let callee = self.module.declare_func_in_func(helper, builder.func);
                builder.ins().call(callee, &operands);
                Ok(())
            }
            EnvOp::ReadText | EnvOp::ReadBytes => {
                let binary = op == EnvOp::ReadBytes;
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("file read call has no destination".to_owned())
                })?;
                let shell = resolve_fs_read_shell(
                    self.mir,
                    local_type(function, dest_local)?,
                    if binary {
                        Primitive::Buffer
                    } else {
                        Primitive::String
                    },
                )?;
                check_operand(0, Type::primitive(Primitive::String))?;
                let path = self.emit_operand(
                    builder,
                    env_arg(0)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                // The path is borrowed for the call only; its slot
                // stays live for its normal drop.
                let (out_slot, out_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let read_fn = self.module.declare_func_in_func(
                    if binary {
                        self.runtime.fs_read_bytes
                    } else {
                        self.runtime.fs_read_text
                    },
                    builder.func,
                );
                let call = if binary {
                    check_operand(1, Type::primitive(Primitive::Int))?;
                    let limit = self.emit_operand(
                        builder,
                        env_arg(1)?,
                        Type::primitive(Primitive::Int),
                        function,
                        slots,
                    )?;
                    builder
                        .ins()
                        .call(read_fn, &[path, limit, out_addr, line_value, column_value])
                } else {
                    builder
                        .ins()
                        .call(read_fn, &[path, out_addr, line_value, column_value])
                };
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("file read returned no value".to_owned())
                })?;
                // Private status: -1 success (the out slot holds the
                // newly owned file contents), otherwise the exact
                // nonnegative `FileError` tag with the out slot
                // cleared by the runtime.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let payload_ptr = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    span,
                )?;
                let ok_offset = field_offset(shell.ok_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), payload_ptr, result_ptr, ok_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.file_error_layout, status, span)?;
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    span,
                )?;
                let err_offset = field_offset(shell.err_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), error_ptr, result_ptr, err_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::WriteText | EnvOp::WriteBytes => {
                let binary = op == EnvOp::WriteBytes;
                let payload = if binary {
                    Primitive::Buffer
                } else {
                    Primitive::String
                };
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("file write call has no destination".to_owned())
                })?;
                let shell = resolve_fs_write_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::primitive(Primitive::String))?;
                check_operand(1, Type::primitive(payload))?;
                // Both operands are evaluated in order and borrowed
                // for the call only; neither slot is moved or
                // cleared, so both stay live for their normal drop.
                let path = self.emit_operand(
                    builder,
                    env_arg(0)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                let text = self.emit_operand(
                    builder,
                    env_arg(1)?,
                    Type::primitive(payload),
                    function,
                    slots,
                )?;
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let write_fn = self.module.declare_func_in_func(
                    if binary {
                        self.runtime.fs_write_bytes
                    } else {
                        self.runtime.fs_write_text
                    },
                    builder.func,
                );
                let call = builder
                    .ins()
                    .call(write_fn, &[path, text, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("file write returned no value".to_owned())
                })?;
                // Private status: -1 success, otherwise the exact
                // nonnegative `FileError` tag. Success is the unit
                // `Ok` of `Result[void, FileError]`: the verified
                // shell carries no payload field to store.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.file_error_layout, status, span)?;
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    span,
                )?;
                let err_offset = field_offset(shell.err_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), error_ptr, result_ptr, err_offset);
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::JsonParse => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_parse` call has no destination".to_owned())
                })?;
                let shell = resolve_json_parse_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::primitive(Primitive::String))?;
                let text = self.emit_operand(
                    builder,
                    env_arg(0)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                // The text is borrowed for the call only; its slot
                // stays live for its normal drop. Both out slots
                // are pre-zeroed: the runtime writes the fresh
                // owned handle on success (and clears it on
                // error), and the detail offset for tags 0-5.
                let (out_slot, out_addr) = env_out_slot(builder);
                let (detail_slot, detail_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let parse_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_parse, builder.func);
                let call = builder.ins().call(
                    parse_fn,
                    &[text, out_addr, detail_addr, line_value, column_value],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_parse returned no value".to_owned())
                })?;
                // Private status: -1 success (the out slot holds
                // the fresh `JsonValue` handle), otherwise the
                // exact nonnegative `JsonError` tag. For tags
                // 0-5 the detail slot holds the byte offset,
                // stored at the checked payload offset of the
                // error shell; tags 6-8 are unit and store
                // nothing, so no NULL detail ever lands in a
                // payload field.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let detail_block = builder.create_block();
                let unit_block = builder.create_block();
                let error_join_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let handle = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    handle,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.json_error_layout, status, span)?;
                let detail = builder
                    .ins()
                    .stack_load(types::I64, types::I64, detail_slot, 0);
                let has_detail = builder
                    .ins()
                    .icmp_imm_s(IntCC::SignedLessThanOrEqual, status, 5);
                builder
                    .ins()
                    .brif(has_detail, detail_block, &[], unit_block, &[]);
                builder.switch_to_block(detail_block);
                let detail_offset = field_offset(shell.detail_offset)?;
                builder
                    .ins()
                    .store(MemFlagsData::new(), detail, error_ptr, detail_offset);
                builder.ins().jump(error_join_block, &[]);
                builder.switch_to_block(unit_block);
                builder.ins().jump(error_join_block, &[]);
                builder.switch_to_block(error_join_block);
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::JsonSerialize => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__json_serialize` call has no destination".to_owned(),
                    )
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::primitive(Primitive::String) {
                    return Err(CodegenError::Unsupported(format!(
                        "`__json_serialize` destination `{dest_ty}` is not `string`"
                    )));
                }
                check_operand(0, Type::JsonValue)?;
                // The value is borrowed for the call only; its
                // slot stays live for its normal drop. The
                // runtime returns one fresh owned string (it can
                // fail only by allocation trap), stored directly.
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let serialize_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_serialize, builder.func);
                let call = builder
                    .ins()
                    .call(serialize_fn, &[value, line_value, column_value]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_serialize returned no value".to_owned())
                })?;
                store_local(builder, dest_local, slots, handle)
            }
            EnvOp::JsonField => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_field` call has no destination".to_owned())
                })?;
                let shell = resolve_json_field_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::JsonValue)?;
                check_operand(1, Type::primitive(Primitive::String))?;
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                let key = self.emit_operand(
                    builder,
                    env_arg(1)?,
                    Type::primitive(Primitive::String),
                    function,
                    slots,
                )?;
                // Both operands are borrowed for the call only
                // and stay live for their normal drop. Both out
                // slots are pre-zeroed (handle and present flag).
                let (out_slot, out_addr) = env_out_slot(builder);
                let (present_slot, present_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let field_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_field, builder.func);
                let call = builder.ins().call(
                    field_fn,
                    &[value, key, out_addr, present_addr, line_value, column_value],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_field returned no value".to_owned())
                })?;
                self.emit_json_option_result(
                    builder,
                    &shell,
                    dest_local,
                    slots,
                    out_slot,
                    present_slot,
                    status,
                    span,
                )
            }
            EnvOp::JsonAt => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_at` call has no destination".to_owned())
                })?;
                let shell = resolve_json_at_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::JsonValue)?;
                check_operand(1, Type::int())?;
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                let index =
                    self.emit_operand(builder, env_arg(1)?, Type::int(), function, slots)?;
                // Both operands are borrowed/evaluated for the
                // call only and stay live for their normal drop.
                // Both out slots are pre-zeroed.
                let (out_slot, out_addr) = env_out_slot(builder);
                let (present_slot, present_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let at_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_at, builder.func);
                let call = builder.ins().call(
                    at_fn,
                    &[
                        value,
                        index,
                        out_addr,
                        present_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_at returned no value".to_owned())
                })?;
                self.emit_json_option_result(
                    builder,
                    &shell,
                    dest_local,
                    slots,
                    out_slot,
                    present_slot,
                    status,
                    span,
                )
            }
            EnvOp::JsonAsString => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__json_as_string` call has no destination".to_owned(),
                    )
                })?;
                let shell =
                    resolve_json_as_string_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::JsonValue)?;
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                // The value is borrowed for the call only; the
                // pre-zeroed out slot receives one fresh owned
                // string on success (cleared on error).
                let (out_slot, out_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let as_string_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_as_string, builder.func);
                let call = builder
                    .ins()
                    .call(as_string_fn, &[value, out_addr, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_as_string returned no value".to_owned())
                })?;
                // Private status: -1 success (the out slot holds
                // the fresh string), otherwise the exact
                // nonnegative `JsonError` tag.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let string_ptr = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    string_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.json_error_layout, status, span)?;
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::JsonAsInt => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_as_int` call has no destination".to_owned())
                })?;
                let shell = resolve_json_as_int_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::JsonValue)?;
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                // The value is borrowed for the call only; the
                // pre-zeroed out slot receives the integer on
                // success (cleared on error).
                let (out_slot, out_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let as_int_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_as_int, builder.func);
                let call = builder
                    .ins()
                    .call(as_int_fn, &[value, out_addr, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_as_int returned no value".to_owned())
                })?;
                // Private status: -1 success (the out slot holds
                // the integer), otherwise the exact nonnegative
                // `JsonError` tag.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let int_value = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    int_value,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.json_error_layout, status, span)?;
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::JsonAsBool => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_as_bool` call has no destination".to_owned())
                })?;
                let shell =
                    resolve_json_as_bool_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::JsonValue)?;
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                // The value is borrowed for the call only; the
                // pre-zeroed out slot receives the `i64` truth
                // value on success (cleared on error).
                let (out_slot, out_addr) = env_out_slot(builder);
                let (line_value, column_value) = env_call_location(builder, self.sources, span);
                let as_bool_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_as_bool, builder.func);
                let call = builder
                    .ins()
                    .call(as_bool_fn, &[value, out_addr, line_value, column_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_as_bool returned no value".to_owned())
                })?;
                // Private status: -1 success (the out slot holds
                // the `i64` truth value), otherwise the exact
                // nonnegative `JsonError` tag. The success value
                // is reduced to the payload's machine width when
                // that width is `I8` (`bool`), using the payload
                // type resolved from the verified shell.
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let raw = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let payload = if machine_type_for_target(self.target, shell.ok_payload_ty)
                    == Some(types::I8)
                {
                    builder.ins().ireduce(types::I8, raw)
                } else {
                    raw
                };
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    payload,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.json_error_layout, status, span)?;
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::JsonIsNull => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__json_is_null` call has no destination".to_owned())
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::bool() {
                    return Err(CodegenError::Unsupported(format!(
                        "`__json_is_null` destination `{dest_ty}` is not `bool`"
                    )));
                }
                check_operand(0, Type::JsonValue)?;
                // The value is borrowed for the call only; its
                // slot stays live for its normal drop. The `i64`
                // result is reduced to the `bool` destination by
                // comparison with zero.
                let value =
                    self.emit_operand(builder, env_arg(0)?, Type::JsonValue, function, slots)?;
                let is_null_fn = self
                    .module
                    .declare_func_in_func(self.runtime.json_is_null, builder.func);
                let call = builder.ins().call(is_null_fn, &[value]);
                let raw = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_json_is_null returned no value".to_owned())
                })?;
                let is_null = builder.ins().icmp_imm_s(IntCC::NotEqual, raw, 0);
                store_local(builder, dest_local, slots, is_null)
            }
            EnvOp::ProcessRun
            | EnvOp::ProcessRunWithLimit
            | EnvOp::ProcessRunStreamed
            | EnvOp::ProcessSpawn => {
                self.emit_process_run_call(builder, function, op, dest, args, span, slots)
            }
            EnvOp::ProcessStdout => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__process_stdout` call has no destination".to_owned(),
                    )
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::primitive(Primitive::Buffer) {
                    return Err(CodegenError::Unsupported(format!(
                        "`__process_stdout` destination `{dest_ty}` is not `buffer`"
                    )));
                }
                check_operand(0, Type::ProcessOutput)?;
                // The output is borrowed for the call only; its
                // slot stays live for its normal drop. The runtime
                // returns one fresh independent buffer (it can fail
                // only by allocation trap), stored directly.
                let output =
                    self.emit_operand(builder, env_arg(0)?, Type::ProcessOutput, function, slots)?;
                let stdout_fn = self
                    .module
                    .declare_func_in_func(self.runtime.process_stdout, builder.func);
                let (line, column) = env_call_location(builder, self.sources, span);
                let call = builder.ins().call(stdout_fn, &[output, line, column]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_process_stdout returned no value".to_owned())
                })?;
                store_local(builder, dest_local, slots, handle)
            }
            EnvOp::ProcessStderr => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__process_stderr` call has no destination".to_owned(),
                    )
                })?;
                let dest_ty = local_type(function, dest_local)?;
                if dest_ty != Type::primitive(Primitive::Buffer) {
                    return Err(CodegenError::Unsupported(format!(
                        "`__process_stderr` destination `{dest_ty}` is not `buffer`"
                    )));
                }
                check_operand(0, Type::ProcessOutput)?;
                // The output is borrowed for the call only; its
                // slot stays live for its normal drop. The runtime
                // returns one fresh independent buffer (it can fail
                // only by allocation trap), stored directly.
                let output =
                    self.emit_operand(builder, env_arg(0)?, Type::ProcessOutput, function, slots)?;
                let stderr_fn = self
                    .module
                    .declare_func_in_func(self.runtime.process_stderr, builder.func);
                let (line, column) = env_call_location(builder, self.sources, span);
                let call = builder.ins().call(stderr_fn, &[output, line, column]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_process_stderr returned no value".to_owned())
                })?;
                store_local(builder, dest_local, slots, handle)
            }
            EnvOp::ProcessStatus => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__process_status` call has no destination".to_owned(),
                    )
                })?;
                let shell =
                    resolve_process_status_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::ProcessOutput)?;
                // The output is borrowed for the call only; its
                // slot stays live for its normal drop. The
                // pre-zeroed detail slot receives the termination
                // payload; the C `int32_t` result is the
                // termination tag in `Termination` variant order.
                // No `L, C` pair crosses this ABI.
                let output =
                    self.emit_operand(builder, env_arg(0)?, Type::ProcessOutput, function, slots)?;
                let (detail_slot, detail_addr) = env_out_slot(builder);
                let status_fn = self
                    .module
                    .declare_func_in_func(self.runtime.process_status, builder.func);
                let call = builder.ins().call(status_fn, &[output, detail_addr]);
                let tag = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_process_status returned no value".to_owned())
                })?;
                // Tag 0 is `Exited(detail)` and tag 1 is
                // `Signaled(detail)`, stored at the checked
                // payload offsets of the verified shell (the
                // resolver has verified both discriminants equal
                // those canonical tags). Any other tag violates
                // the runtime contract for a sealed output this
                // call read, so it traps as unreachable instead
                // of materializing a wrong variant; the detail
                // slot is loaded only on the two handled paths.
                let exited_block = builder.create_block();
                let signaled_check_block = builder.create_block();
                let signaled_block = builder.create_block();
                let unknown_block = builder.create_block();
                let continuation = builder.create_block();
                let is_exited = builder.ins().icmp_imm_s(IntCC::Equal, tag, 0);
                builder
                    .ins()
                    .brif(is_exited, exited_block, &[], signaled_check_block, &[]);
                builder.switch_to_block(signaled_check_block);
                let is_signaled = builder.ins().icmp_imm_s(IntCC::Equal, tag, 1);
                builder
                    .ins()
                    .brif(is_signaled, signaled_block, &[], unknown_block, &[]);
                builder.switch_to_block(exited_block);
                let detail = builder
                    .ins()
                    .stack_load(types::I64, types::I64, detail_slot, 0);
                let shell_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.exited_discriminant,
                    shell.exited_offset,
                    detail,
                    span,
                )?;
                store_local(builder, dest_local, slots, shell_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(signaled_block);
                let detail = builder
                    .ins()
                    .stack_load(types::I64, types::I64, detail_slot, 0);
                let shell_ptr = self.emit_result_with_payload(
                    builder,
                    shell.layout,
                    shell.signaled_discriminant,
                    shell.signaled_offset,
                    detail,
                    span,
                )?;
                store_local(builder, dest_local, slots, shell_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(unknown_block);
                self.emit_runtime_trap(builder, span, TrapKind::Unreachable)?;
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::ProcessPump => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported("`__process_pump` call has no destination".to_owned())
                })?;
                let shell = resolve_process_result_shell(
                    self.mir,
                    local_type(function, dest_local)?,
                    "`__process_pump`",
                    Type::int(),
                )?;
                check_operand(0, Type::Child)?;
                check_operand(1, Type::primitive(Primitive::Buffer))?;
                check_operand(2, Type::int())?;
                check_operand(3, Type::int())?;
                // ADR-031: `pump`'s `mut child` passes the handle
                // *value* loaded from its slot, never the slot
                // address (like `Append`); the child, the input
                // buffer and both scalars are borrowed for the
                // call only and stay live in their slots for
                // their normal drop. No ceiling or offset/timeout
                // validation is imposed here: the runtime rejects
                // out-of-range offsets and timeouts below -1 as
                // `InvalidArgument` before any I/O.
                let child =
                    self.emit_operand(builder, env_arg(0)?, Type::Child, function, slots)?;
                let input = self.emit_operand(
                    builder,
                    env_arg(1)?,
                    Type::primitive(Primitive::Buffer),
                    function,
                    slots,
                )?;
                let offset =
                    self.emit_operand(builder, env_arg(2)?, Type::int(), function, slots)?;
                let timeout_ms =
                    self.emit_operand(builder, env_arg(3)?, Type::int(), function, slots)?;
                // The pre-zeroed `i64 *` out slot receives the
                // accepted byte count on success (cleared on
                // error by the runtime).
                let (out_slot, out_addr) = env_out_slot(builder);
                let pump_fn = self
                    .module
                    .declare_func_in_func(self.runtime.process_pump, builder.func);
                let call = builder
                    .ins()
                    .call(pump_fn, &[child, input, offset, timeout_ms, out_addr]);
                let raw_status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_process_pump returned no value".to_owned())
                })?;
                // Private status: the C `int32_t` result is `-1`
                // success (the out slot holds the accepted count),
                // otherwise the exact nonnegative `ProcessError`
                // tag. Sign-extend once to the `i64` shape the
                // branching and the shared error-shell helper
                // consume; no cleared count ever becomes a Yom
                // value.
                let status = builder.ins().sextend(types::I64, raw_status);
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let accepted = builder
                    .ins()
                    .stack_load(types::I64, types::I64, out_slot, 0);
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    shell.ok_offset,
                    accepted,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.process_error_layout, status, span)?;
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::ProcessStdoutChunk | EnvOp::ProcessStderrChunk => {
                self.emit_process_chunk_call(builder, function, op, dest, args, span, slots)
            }
            EnvOp::ProcessCloseStdin => {
                let dest_local = dest.ok_or_else(|| {
                    CodegenError::Unsupported(
                        "`__process_close_stdin` call has no destination".to_owned(),
                    )
                })?;
                let shell =
                    resolve_process_close_stdin_shell(self.mir, local_type(function, dest_local)?)?;
                check_operand(0, Type::Child)?;
                // ADR-031: the `mut child` handle *value*, never
                // its slot address; the child stays live in its
                // slot for its normal `yom_child_drop`. No out
                // parameter crosses this ABI.
                let child =
                    self.emit_operand(builder, env_arg(0)?, Type::Child, function, slots)?;
                let close_fn = self
                    .module
                    .declare_func_in_func(self.runtime.process_close_stdin, builder.func);
                let call = builder.ins().call(close_fn, &[child]);
                let raw_status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported(
                        "yom_process_close_stdin returned no value".to_owned(),
                    )
                })?;
                // Private status: the C `int32_t` result is `-1`
                // success (the unit `Ok` of
                // `Result[void, ProcessError]`), otherwise the
                // exact nonnegative `ProcessError` tag.
                let status = builder.ins().sextend(types::I64, raw_status);
                let success_block = builder.create_block();
                let failure_block = builder.create_block();
                let continuation = builder.create_block();
                let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
                builder
                    .ins()
                    .brif(is_success, success_block, &[], failure_block, &[]);
                builder.switch_to_block(success_block);
                let result_ptr = self.emit_tagged_shell(
                    builder,
                    shell.result_layout,
                    shell.ok_discriminant,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(failure_block);
                let error_ptr =
                    self.emit_error_shell(builder, shell.process_error_layout, status, span)?;
                let result_ptr = self.emit_result_with_payload(
                    builder,
                    shell.result_layout,
                    shell.err_discriminant,
                    shell.err_offset,
                    error_ptr,
                    span,
                )?;
                store_local(builder, dest_local, slots, result_ptr)?;
                builder.ins().jump(continuation, &[]);
                builder.switch_to_block(continuation);
                Ok(())
            }
            EnvOp::ProcessExited | EnvOp::ProcessDone | EnvOp::ProcessStdinClosed => {
                self.emit_process_bool_call(builder, function, op, dest, args, span, slots)
            }
            EnvOp::ProcessFinish | EnvOp::ProcessCancel => {
                self.emit_process_finish_call(builder, function, op, dest, args, span, slots)
            }
        }
    }

    /// Emits the shared run family (P5.14): `ProcessRun`,
    /// `ProcessRunWithLimit`, `ProcessRunStreamed` and
    /// (ADR-031) `ProcessSpawn` differ only in the runtime
    /// symbol, the `Ok` shell payload (`ProcessOutput` vs
    /// `Child`) and, for the limit twin, one
    /// extra borrowed `int` operand. All operands are evaluated
    /// in order and borrowed for the call only; neither slot is
    /// moved or cleared, so all stay live for their normal
    /// drop. The run ABI carries no `L, C` pair `(executable,
    /// args, out)`, with `run_with_limit` inserting the plain
    /// `i64` budget before `out`: codegen imposes no ceiling
    /// and passes negatives through for the runtime to reject
    /// as `InvalidArgument` before launch (ADR-029 as amended;
    /// zero is the runtime's empty-output budget). `run`
    /// keeps the runtime's two-argument default capture and
    /// `run_streamed` uses the identical ABI/signature, with
    /// the runtime streaming instead so the handle it writes
    /// carries empty streams and the termination status.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_process_run_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        op: EnvOp,
        dest: Option<LocalId>,
        args: &[Operand],
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let (private, run_id) = match op {
            EnvOp::ProcessRun => ("`__process_run`", self.runtime.process_run),
            EnvOp::ProcessRunWithLimit => (
                "`__process_run_with_limit`",
                self.runtime.process_run_with_limit,
            ),
            EnvOp::ProcessRunStreamed => (
                "`__process_run_streamed`",
                self.runtime.process_run_streamed,
            ),
            // ADR-031: `spawn` follows `run` exactly (same ABI,
            // same operands, same `i32` status), differing only
            // in the runtime symbol and the `Child` `Ok` shell.
            EnvOp::ProcessSpawn => ("`__process_spawn`", self.runtime.process_spawn),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "env operation `{}` is not a process run operation",
                    env_runtime_symbol(other)
                )));
            }
        };
        let dest_local = dest.ok_or_else(|| {
            CodegenError::Unsupported(format!("{private} call has no destination"))
        })?;
        let shell = if matches!(op, EnvOp::ProcessSpawn) {
            resolve_process_spawn_shell(self.mir, local_type(function, dest_local)?)?
        } else {
            resolve_process_run_shell(self.mir, local_type(function, dest_local)?, private)?
        };
        let arg = |index: usize| -> Result<&Operand, CodegenError> {
            args.get(index).ok_or_else(|| {
                CodegenError::Unsupported(format!(
                    "env operation `{}` is missing argument {index}",
                    env_runtime_symbol(op)
                ))
            })
        };
        let check_operand = |index: usize, expected: Type| -> Result<(), CodegenError> {
            let actual = operand_type(function, arg(index)?)?;
            if actual == expected {
                Ok(())
            } else {
                Err(CodegenError::Unsupported(format!(
                    "env operation `{}` argument {index} has type `{actual}`, expected `{expected}`",
                    env_runtime_symbol(op)
                )))
            }
        };
        check_operand(0, Type::primitive(Primitive::String))?;
        check_operand(1, Type::Arguments)?;
        let with_limit = matches!(op, EnvOp::ProcessRunWithLimit);
        if with_limit {
            check_operand(2, Type::int())?;
        }
        let executable = self.emit_operand(
            builder,
            arg(0)?,
            Type::primitive(Primitive::String),
            function,
            slots,
        )?;
        let arguments = self.emit_operand(builder, arg(1)?, Type::Arguments, function, slots)?;
        let max_bytes = if with_limit {
            Some(self.emit_operand(builder, arg(2)?, Type::int(), function, slots)?)
        } else {
            None
        };
        let (out_slot, out_addr) = env_out_slot(builder);
        let run_fn = self.module.declare_func_in_func(run_id, builder.func);
        let call = match max_bytes {
            Some(max_bytes) => builder
                .ins()
                .call(run_fn, &[executable, arguments, max_bytes, out_addr]),
            None => builder
                .ins()
                .call(run_fn, &[executable, arguments, out_addr]),
        };
        let raw_status = *builder.inst_results(call).first().ok_or_else(|| {
            CodegenError::Unsupported(format!("{} returned no value", env_runtime_symbol(op)))
        })?;
        // Private status: the C `int32_t` result is `-1` success
        // (the out slot holds the fresh sealed `ProcessOutput`
        // handle, or the fresh `Child` handle for `spawn`),
        // otherwise the exact nonnegative
        // `ProcessError` tag with the out slot cleared by the
        // runtime. Sign-extend once to the `i64` shape the
        // branching and the shared error-shell helper already
        // consume; no cleared NULL handle ever becomes a Yom
        // value.
        let status = builder.ins().sextend(types::I64, raw_status);
        let success_block = builder.create_block();
        let failure_block = builder.create_block();
        let continuation = builder.create_block();
        let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
        builder
            .ins()
            .brif(is_success, success_block, &[], failure_block, &[]);
        builder.switch_to_block(success_block);
        let handle = builder
            .ins()
            .stack_load(types::I64, types::I64, out_slot, 0);
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.ok_discriminant,
            shell.ok_offset,
            handle,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(failure_block);
        let error_ptr = self.emit_error_shell(builder, shell.process_error_layout, status, span)?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.err_discriminant,
            shell.err_offset,
            error_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(continuation);
        Ok(())
    }

    /// Emits one chunk-copy operation (`__process_stdout_chunk`
    /// / `__process_stderr_chunk`, ADR-031): the child is
    /// borrowed for the call only (its slot stays live for its
    /// normal drop) and the runtime returns one fresh
    /// independent buffer copy of the latest chunk, stored
    /// directly. These are the only ADR-031 operations carrying
    /// an `L, C` pair: the call's own line/column, used if the
    /// copy allocation traps; every other child operation
    /// passes zeroed coordinates by carrying no pair at all.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_process_chunk_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        op: EnvOp,
        dest: Option<LocalId>,
        args: &[Operand],
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let (private, chunk_id) = match op {
            EnvOp::ProcessStdoutChunk => (
                "`__process_stdout_chunk`",
                self.runtime.process_stdout_chunk,
            ),
            EnvOp::ProcessStderrChunk => (
                "`__process_stderr_chunk`",
                self.runtime.process_stderr_chunk,
            ),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "env operation `{}` is not a process chunk operation",
                    env_runtime_symbol(other)
                )));
            }
        };
        let dest_local = dest.ok_or_else(|| {
            CodegenError::Unsupported(format!("{private} call has no destination"))
        })?;
        let dest_ty = local_type(function, dest_local)?;
        if dest_ty != Type::primitive(Primitive::Buffer) {
            return Err(CodegenError::Unsupported(format!(
                "{private} destination `{dest_ty}` is not `buffer`"
            )));
        }
        let arg = args.first().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "env operation `{}` is missing argument 0",
                env_runtime_symbol(op)
            ))
        })?;
        let actual = operand_type(function, arg)?;
        if actual != Type::Child {
            return Err(CodegenError::Unsupported(format!(
                "env operation `{}` argument 0 has type `{actual}`, expected `Child`",
                env_runtime_symbol(op)
            )));
        }
        let child = self.emit_operand(builder, arg, Type::Child, function, slots)?;
        let chunk_fn = self.module.declare_func_in_func(chunk_id, builder.func);
        let (line, column) = env_call_location(builder, self.sources, span);
        let call = builder.ins().call(chunk_fn, &[child, line, column]);
        let handle = *builder.inst_results(call).first().ok_or_else(|| {
            CodegenError::Unsupported(format!("{} returned no value", env_runtime_symbol(op)))
        })?;
        store_local(builder, dest_local, slots, handle)
    }

    /// Emits one child predicate (`__process_exited`,
    /// `__process_done`, `__process_stdin_closed`, ADR-031):
    /// the child is borrowed for the call only and the C `i32`
    /// 0/1 result is reduced to the `bool` destination by
    /// comparison with zero. The predicates carry no `L, C`
    /// pair, so the call span is not needed here.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_process_bool_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        op: EnvOp,
        dest: Option<LocalId>,
        args: &[Operand],
        _span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let (private, bool_id) = match op {
            EnvOp::ProcessExited => ("`__process_exited`", self.runtime.process_exited),
            EnvOp::ProcessDone => ("`__process_done`", self.runtime.process_done),
            EnvOp::ProcessStdinClosed => (
                "`__process_stdin_closed`",
                self.runtime.process_stdin_closed,
            ),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "env operation `{}` is not a process predicate operation",
                    env_runtime_symbol(other)
                )));
            }
        };
        let dest_local = dest.ok_or_else(|| {
            CodegenError::Unsupported(format!("{private} call has no destination"))
        })?;
        let dest_ty = local_type(function, dest_local)?;
        if dest_ty != Type::bool() {
            return Err(CodegenError::Unsupported(format!(
                "{private} destination `{dest_ty}` is not `bool`"
            )));
        }
        let arg = args.first().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "env operation `{}` is missing argument 0",
                env_runtime_symbol(op)
            ))
        })?;
        let actual = operand_type(function, arg)?;
        if actual != Type::Child {
            return Err(CodegenError::Unsupported(format!(
                "env operation `{}` argument 0 has type `{actual}`, expected `Child`",
                env_runtime_symbol(op)
            )));
        }
        let child = self.emit_operand(builder, arg, Type::Child, function, slots)?;
        let bool_fn = self.module.declare_func_in_func(bool_id, builder.func);
        let call = builder.ins().call(bool_fn, &[child]);
        let raw = *builder.inst_results(call).first().ok_or_else(|| {
            CodegenError::Unsupported(format!("{} returned no value", env_runtime_symbol(op)))
        })?;
        let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, raw, 0);
        store_local(builder, dest_local, slots, flag)
    }

    /// Emits one finalization operation (`__process_finish` /
    /// `__process_cancel`, ADR-031): the `mut` child handle
    /// *value* (never its slot address) is passed with
    /// pre-zeroed `i32 *` kind and `i64 *` detail out slots,
    /// both cleared on error by the runtime. The C `i32`
    /// status is `-1` success — branch on the `i32` kind tag
    /// (`0` builds `Exited(detail)`, `1` builds
    /// `Signaled(detail)` at the checked payload offsets of the
    /// verified `Termination` shell nested in the `Ok` result
    /// shell, any other tag trapping as unreachable) — and
    /// otherwise the exact nonnegative `ProcessError` tag in
    /// the `Err` shell. The child slot stays live for its
    /// normal `yom_child_drop` even after successful
    /// finalization (ADR-031: after finalization only free
    /// local storage).
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_process_finish_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        op: EnvOp,
        dest: Option<LocalId>,
        args: &[Operand],
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let (private, finish_id) = match op {
            EnvOp::ProcessFinish => ("`__process_finish`", self.runtime.process_finish),
            EnvOp::ProcessCancel => ("`__process_cancel`", self.runtime.process_cancel),
            other => {
                return Err(CodegenError::Unsupported(format!(
                    "env operation `{}` is not a process finish operation",
                    env_runtime_symbol(other)
                )));
            }
        };
        let dest_local = dest.ok_or_else(|| {
            CodegenError::Unsupported(format!("{private} call has no destination"))
        })?;
        let shell =
            resolve_process_finish_shell(self.mir, local_type(function, dest_local)?, private)?;
        let arg = args.first().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "env operation `{}` is missing argument 0",
                env_runtime_symbol(op)
            ))
        })?;
        let actual = operand_type(function, arg)?;
        if actual != Type::Child {
            return Err(CodegenError::Unsupported(format!(
                "env operation `{}` argument 0 has type `{actual}`, expected `Child`",
                env_runtime_symbol(op)
            )));
        }
        let child = self.emit_operand(builder, arg, Type::Child, function, slots)?;
        let (kind_slot, kind_addr) = env_out_slot(builder);
        let (detail_slot, detail_addr) = env_out_slot(builder);
        let finish_fn = self.module.declare_func_in_func(finish_id, builder.func);
        let call = builder
            .ins()
            .call(finish_fn, &[child, kind_addr, detail_addr]);
        let raw_status = *builder.inst_results(call).first().ok_or_else(|| {
            CodegenError::Unsupported(format!("{} returned no value", env_runtime_symbol(op)))
        })?;
        let status = builder.ins().sextend(types::I64, raw_status);
        let success_block = builder.create_block();
        let failure_block = builder.create_block();
        let continuation = builder.create_block();
        let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
        builder
            .ins()
            .brif(is_success, success_block, &[], failure_block, &[]);
        builder.switch_to_block(success_block);
        let kind = builder
            .ins()
            .stack_load(types::I64, types::I32, kind_slot, 0);
        let exited_block = builder.create_block();
        let signaled_check_block = builder.create_block();
        let signaled_block = builder.create_block();
        let unknown_block = builder.create_block();
        let is_exited = builder.ins().icmp_imm_s(IntCC::Equal, kind, 0);
        builder
            .ins()
            .brif(is_exited, exited_block, &[], signaled_check_block, &[]);
        builder.switch_to_block(signaled_check_block);
        let is_signaled = builder.ins().icmp_imm_s(IntCC::Equal, kind, 1);
        builder
            .ins()
            .brif(is_signaled, signaled_block, &[], unknown_block, &[]);
        builder.switch_to_block(exited_block);
        let detail = builder
            .ins()
            .stack_load(types::I64, types::I64, detail_slot, 0);
        let termination_ptr = self.emit_result_with_payload(
            builder,
            shell.termination_layout,
            shell.exited_discriminant,
            shell.exited_offset,
            detail,
            span,
        )?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.ok_discriminant,
            shell.ok_offset,
            termination_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(signaled_block);
        let detail = builder
            .ins()
            .stack_load(types::I64, types::I64, detail_slot, 0);
        let termination_ptr = self.emit_result_with_payload(
            builder,
            shell.termination_layout,
            shell.signaled_discriminant,
            shell.signaled_offset,
            detail,
            span,
        )?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.ok_discriminant,
            shell.ok_offset,
            termination_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(unknown_block);
        self.emit_runtime_trap(builder, span, TrapKind::Unreachable)?;
        builder.switch_to_block(failure_block);
        let error_ptr = self.emit_error_shell(builder, shell.process_error_layout, status, span)?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.err_discriminant,
            shell.err_offset,
            error_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(continuation);
        Ok(())
    }

    /// Allocates one enum shell of `layout` and stores the static
    /// `discriminant` tag at offset 0, for the verified OS result
    /// shells whose active variant is known at emission time.
    fn emit_tagged_shell(
        &mut self,
        builder: &mut FunctionBuilder,
        layout: Layout,
        discriminant: u32,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let ptr = self.emit_alloc(builder, layout, span)?;
        let tag = builder.ins().iconst(types::I32, i64::from(discriminant));
        builder.ins().store(MemFlagsData::new(), tag, ptr, 0);
        Ok(ptr)
    }

    /// Allocates one closed OS error enum shell of `layout` whose
    /// tag is the runtime's exact nonnegative status tag, reduced
    /// to the `u32` discriminant width (`status` is the call's
    /// `i64` result in the failure block, where `-1`/`-2` have
    /// already been excluded by the branch). The shell resolvers
    /// have verified that this tag is the discriminant of the
    /// same-named canonical variant, so no mis-tagged error value
    /// can be materialized.
    fn emit_error_shell(
        &mut self,
        builder: &mut FunctionBuilder,
        layout: Layout,
        status: CraneliftValue,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let ptr = self.emit_alloc(builder, layout, span)?;
        let tag = builder.ins().ireduce(types::I32, status);
        builder.ins().store(MemFlagsData::new(), tag, ptr, 0);
        Ok(ptr)
    }

    /// Allocates a verified result shell with discriminant
    /// `discriminant` and stores `value` at `offset` (ADR-030
    /// JSON emission; the shell resolvers have already verified
    /// the payload type and offset from MIR metadata).
    fn emit_result_with_payload(
        &mut self,
        builder: &mut FunctionBuilder,
        layout: Layout,
        discriminant: u32,
        offset: usize,
        value: CraneliftValue,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let ptr = self.emit_tagged_shell(builder, layout, discriminant, span)?;
        let offset = field_offset(offset)?;
        builder.ins().store(MemFlagsData::new(), value, ptr, offset);
        Ok(ptr)
    }

    /// Builds the `Ok(Some/None)` or `Err` destination for a
    /// completed `__json_field` / `__json_at` call (ADR-030) from
    /// the private status and the pre-zeroed out slots: status
    /// `-1` with `*out_present` 1 is `Ok(Some(handle))`, with 0
    /// is `Ok(None)`, and any other present value is the unit
    /// `Err(JsonError.WrongKind)`; any other status is
    /// `Err(JsonError)` storing the exact runtime tag. The
    /// handled runtime path has already cleared the out slots on
    /// absence/error, and no cleared NULL handle is ever stored:
    /// the `Some` block is reachable only on present = 1.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors emit_call's threaded emission context"
    )]
    fn emit_json_option_result(
        &mut self,
        builder: &mut FunctionBuilder,
        shell: &JsonOptionResultShell,
        dest_local: LocalId,
        slots: &[StackSlot],
        out_slot: StackSlot,
        present_slot: StackSlot,
        status: CraneliftValue,
        span: SourceSpan,
    ) -> Result<(), CodegenError> {
        let present_check_block = builder.create_block();
        let absent_check_block = builder.create_block();
        let some_block = builder.create_block();
        let none_block = builder.create_block();
        let wrong_kind_block = builder.create_block();
        let failure_block = builder.create_block();
        let continuation = builder.create_block();
        let is_success = builder.ins().icmp_imm_s(IntCC::Equal, status, -1);
        builder
            .ins()
            .brif(is_success, present_check_block, &[], failure_block, &[]);
        builder.switch_to_block(present_check_block);
        let present = builder
            .ins()
            .stack_load(types::I64, types::I64, present_slot, 0);
        let is_one = builder.ins().icmp_imm_s(IntCC::Equal, present, 1);
        builder
            .ins()
            .brif(is_one, some_block, &[], absent_check_block, &[]);
        builder.switch_to_block(absent_check_block);
        let is_zero = builder.ins().icmp_imm_s(IntCC::Equal, present, 0);
        builder
            .ins()
            .brif(is_zero, none_block, &[], wrong_kind_block, &[]);
        builder.switch_to_block(some_block);
        let handle = builder
            .ins()
            .stack_load(types::I64, types::I64, out_slot, 0);
        let option_ptr = self.emit_result_with_payload(
            builder,
            shell.option_layout,
            shell.some_discriminant,
            shell.some_offset,
            handle,
            span,
        )?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.ok_discriminant,
            shell.ok_offset,
            option_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(none_block);
        let option_ptr =
            self.emit_tagged_shell(builder, shell.option_layout, shell.none_discriminant, span)?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.ok_discriminant,
            shell.ok_offset,
            option_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(wrong_kind_block);
        let error_ptr = self.emit_tagged_shell(
            builder,
            shell.json_error_layout,
            shell.wrong_kind_discriminant,
            span,
        )?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.err_discriminant,
            shell.err_offset,
            error_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(failure_block);
        let error_ptr = self.emit_error_shell(builder, shell.json_error_layout, status, span)?;
        let result_ptr = self.emit_result_with_payload(
            builder,
            shell.result_layout,
            shell.err_discriminant,
            shell.err_offset,
            error_ptr,
            span,
        )?;
        store_local(builder, dest_local, slots, result_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(continuation);
        Ok(())
    }

    fn collection_descriptor_ref(
        &self,
        builder: &mut FunctionBuilder,
        ty: Type,
    ) -> Result<(CraneliftValue, i64), CodegenError> {
        if let Some(&data_id) = self.descriptors.get(&ty) {
            let global = self.module.declare_data_in_func(data_id, builder.func);
            let pointer = builder.ins().symbol_value(types::I64, global);
            let len = descriptor_bytes(self.mir, ty)?
                .map(|bytes| bytes.len() as i64)
                .unwrap_or(0);
            Ok((pointer, len))
        } else {
            Ok((builder.ins().iconst(types::I64, 0), 0))
        }
    }

    fn collection_value_addr(
        &mut self,
        builder: &mut FunctionBuilder,
        operand: &Operand,
        expected: Type,
        function: &MirFunction,
        slots: &[StackSlot],
    ) -> Result<CraneliftValue, CodegenError> {
        let value = self.emit_operand(builder, operand, expected, function, slots)?;
        let temp = builder
            .func
            .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                8,
                3,
            ));
        let zero = builder.ins().iconst(types::I64, 0);
        builder.ins().stack_store(types::I64, zero, temp, 0);
        builder.ins().stack_store(types::I64, value, temp, 0);
        Ok(builder.ins().stack_addr(types::I64, temp, 0))
    }

    fn collection_out_slot(&self, builder: &mut FunctionBuilder) -> (StackSlot, CraneliftValue) {
        let slot = builder
            .func
            .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                8,
                3,
            ));
        let zero = builder.ins().iconst(types::I64, 0);
        builder.ins().stack_store(types::I64, zero, slot, 0);
        let addr = builder.ins().stack_addr(types::I64, slot, 0);
        (slot, addr)
    }

    fn load_collection_slot(
        &self,
        builder: &mut FunctionBuilder,
        slot: StackSlot,
        ty: Type,
    ) -> Result<CraneliftValue, CodegenError> {
        let machine = machine_type_for_target(self.target, ty).ok_or_else(|| {
            CodegenError::Unsupported(format!("collection value type `{ty}` has no machine type"))
        })?;
        Ok(builder.ins().stack_load(types::I64, machine, slot, 0))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_collection_option_result(
        &mut self,
        builder: &mut FunctionBuilder,
        dest: LocalId,
        dest_ty: Type,
        out_slot: StackSlot,
        status: CraneliftValue,
        payload: Type,
        op_name: &str,
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let shell = resolve_option_payload_shell(self.mir, dest_ty, payload, op_name)?;
        let some_block = builder.create_block();
        let none_block = builder.create_block();
        let continuation = builder.create_block();
        let present = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
        builder
            .ins()
            .brif(present, some_block, &[], none_block, &[]);
        builder.switch_to_block(some_block);
        let value = self.load_collection_slot(builder, out_slot, payload)?;
        let some_ptr = self.emit_result_with_payload(
            builder,
            shell.layout,
            shell.some_discriminant,
            shell.some_offset,
            value,
            span,
        )?;
        store_local(builder, dest, slots, some_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(none_block);
        let none_ptr =
            self.emit_tagged_shell(builder, shell.layout, shell.none_discriminant, span)?;
        store_local(builder, dest, slots, none_ptr)?;
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(continuation);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn collection_callback_addr(
        &mut self,
        builder: &mut FunctionBuilder,
        kind: CollectionCallbackKind,
        element: Type,
        symbol: Option<SymbolId>,
        op_name: &str,
    ) -> Result<CraneliftValue, CodegenError> {
        let symbol = symbol.ok_or_else(|| {
            CodegenError::Unsupported(format!("`{op_name}` has no resolved callback method"))
        })?;
        let key = CollectionCallbackKey {
            kind,
            element,
            target: symbol,
        };
        let callback = self.callbacks.get(&key).cloned().ok_or_else(|| {
            CodegenError::Unsupported(format!("`{op_name}` collection callback was not declared"))
        })?;
        let callback_ref = self
            .module
            .declare_func_in_func(callback.func_id, builder.func);
        Ok(builder.ins().func_addr(types::I64, callback_ref))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_iter_next(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        dest: LocalId,
        root: LocalId,
        cursor: LocalId,
        slot: LocalId,
        found: LocalId,
        source: yom_mir::IterSourceKind,
        mode: yom_mir::IterMode,
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let _ = span;
        let root_ty = local_type(function, root)?;
        let dest_ty = local_type(function, dest)?;
        let root_value =
            self.emit_operand(builder, &Operand::Local(root), root_ty, function, slots)?;
        let cursor_slot = slots.get(cursor.index()).copied().ok_or_else(|| {
            CodegenError::Unsupported("iteration cursor local is out of range".to_owned())
        })?;
        let slot_slot = slots.get(slot.index()).copied().ok_or_else(|| {
            CodegenError::Unsupported("iteration slot local is out of range".to_owned())
        })?;
        let cursor_ptr = builder.ins().stack_addr(types::I64, cursor_slot, 0);
        let slot_ptr = builder.ins().stack_addr(types::I64, slot_slot, 0);
        let (out_slot, out_addr) = self.collection_out_slot(builder);
        let mode_value = builder.ins().iconst(
            types::I64,
            match mode {
                yom_mir::IterMode::Read => 0,
                yom_mir::IterMode::Mut => 1,
                yom_mir::IterMode::Take => 2,
            },
        );
        let found_value = match source {
            yom_mir::IterSourceKind::Array { length } => {
                let Type::Array { element, .. } = root_ty else {
                    return Err(CodegenError::Unsupported(
                        "array iteration root is not an array".to_owned(),
                    ));
                };
                let item_ty = element.to_type();
                if item_ty != dest_ty {
                    return Err(CodegenError::Unsupported(
                        "array iteration destination type mismatch".to_owned(),
                    ));
                }
                let layout = slot_layout(item_ty).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid iteration element type: {error}"))
                })?;
                let elem_size = builder.ins().iconst(types::I64, layout.size as i64);
                let (desc_ptr, desc_len) = self.collection_descriptor_ref(builder, item_ty)?;
                let desc_len_value = builder.ins().iconst(types::I64, desc_len);
                let length_value = builder.ins().iconst(types::I64, length as i64);
                let func_id = self.runtime.array_iter_next;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder.ins().call(
                    func,
                    &[
                        root_value,
                        length_value,
                        cursor_ptr,
                        mode_value,
                        out_addr,
                        slot_ptr,
                        elem_size,
                        desc_ptr,
                        desc_len_value,
                    ],
                );
                *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("array_iter_next returned no status".to_owned())
                })?
            }
            yom_mir::IterSourceKind::List => {
                let info = collection_info_for_type(self.mir, root_ty).ok_or_else(|| {
                    CodegenError::Unsupported("List iteration root lacks metadata".to_owned())
                })?;
                let item_ty = info.element().ok_or_else(|| {
                    CodegenError::Unsupported("List iteration lacks element type".to_owned())
                })?;
                if item_ty != dest_ty {
                    return Err(CodegenError::Unsupported(
                        "List iteration destination type mismatch".to_owned(),
                    ));
                }
                let layout = slot_layout(item_ty).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid iteration element type: {error}"))
                })?;
                let elem_size = builder.ins().iconst(types::I64, layout.size as i64);
                let (desc_ptr, desc_len) = self.collection_descriptor_ref(builder, item_ty)?;
                let desc_len_value = builder.ins().iconst(types::I64, desc_len);
                let func_id = self.runtime.list_iter_next;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder.ins().call(
                    func,
                    &[
                        root_value,
                        cursor_ptr,
                        mode_value,
                        out_addr,
                        slot_ptr,
                        elem_size,
                        desc_ptr,
                        desc_len_value,
                    ],
                );
                *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("list_iter_next returned no status".to_owned())
                })?
            }
            yom_mir::IterSourceKind::MapKeys => {
                let info = collection_info_for_type(self.mir, root_ty).ok_or_else(|| {
                    CodegenError::Unsupported("Map iteration root lacks metadata".to_owned())
                })?;
                let key_ty = info.key().ok_or_else(|| {
                    CodegenError::Unsupported("Map iteration lacks key type".to_owned())
                })?;
                let value_ty = info.value().ok_or_else(|| {
                    CodegenError::Unsupported("Map iteration lacks value type".to_owned())
                })?;
                if key_ty != dest_ty {
                    return Err(CodegenError::Unsupported(
                        "Map iteration destination type mismatch".to_owned(),
                    ));
                }
                let key_layout = slot_layout(key_ty).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid Map key type: {error}"))
                })?;
                let value_layout = slot_layout(value_ty).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid Map value type: {error}"))
                })?;
                let key_size = builder.ins().iconst(types::I64, key_layout.size as i64);
                let key_align = builder.ins().iconst(types::I64, key_layout.align as i64);
                let value_size = builder.ins().iconst(types::I64, value_layout.size as i64);
                let value_align = builder.ins().iconst(types::I64, value_layout.align as i64);
                let (key_desc_ptr, key_desc_len) =
                    self.collection_descriptor_ref(builder, key_ty)?;
                let (value_desc_ptr, value_desc_len) =
                    self.collection_descriptor_ref(builder, value_ty)?;
                let key_desc_len_value = builder.ins().iconst(types::I64, key_desc_len);
                let value_desc_len_value = builder.ins().iconst(types::I64, value_desc_len);
                let func_id = self.runtime.map_iter_next;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder.ins().call(
                    func,
                    &[
                        root_value,
                        cursor_ptr,
                        mode_value,
                        out_addr,
                        slot_ptr,
                        key_size,
                        key_align,
                        value_size,
                        value_align,
                        key_desc_ptr,
                        key_desc_len_value,
                        value_desc_ptr,
                        value_desc_len_value,
                    ],
                );
                *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("map_iter_next returned no status".to_owned())
                })?
            }
            yom_mir::IterSourceKind::Set => {
                let info = collection_info_for_type(self.mir, root_ty).ok_or_else(|| {
                    CodegenError::Unsupported("Set iteration root lacks metadata".to_owned())
                })?;
                let item_ty = info.element().ok_or_else(|| {
                    CodegenError::Unsupported("Set iteration lacks element type".to_owned())
                })?;
                if item_ty != dest_ty {
                    return Err(CodegenError::Unsupported(
                        "Set iteration destination type mismatch".to_owned(),
                    ));
                }
                let layout = slot_layout(item_ty).map_err(|error| {
                    CodegenError::Unsupported(format!("invalid Set element type: {error}"))
                })?;
                let elem_size = builder.ins().iconst(types::I64, layout.size as i64);
                let elem_align = builder.ins().iconst(types::I64, layout.align as i64);
                let (desc_ptr, desc_len) = self.collection_descriptor_ref(builder, item_ty)?;
                let desc_len_value = builder.ins().iconst(types::I64, desc_len);
                let func_id = self.runtime.set_iter_next;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                let call = builder.ins().call(
                    func,
                    &[
                        root_value,
                        cursor_ptr,
                        mode_value,
                        out_addr,
                        slot_ptr,
                        elem_size,
                        elem_align,
                        desc_ptr,
                        desc_len_value,
                    ],
                );
                *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("set_iter_next returned no status".to_owned())
                })?
            }
        };
        let found_bool = builder.ins().icmp_imm_s(IntCC::NotEqual, found_value, 0);
        store_local(builder, found, slots, found_bool)?;
        let element = self.load_collection_slot(builder, out_slot, dest_ty)?;
        store_local(builder, dest, slots, element)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_iter_write_back(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        value: LocalId,
        root: LocalId,
        slot: LocalId,
        source: yom_mir::IterSourceKind,
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let _ = span;
        let root_ty = local_type(function, root)?;
        let value_ty = local_type(function, value)?;
        let root_value =
            self.emit_operand(builder, &Operand::Local(root), root_ty, function, slots)?;
        let slot_value =
            self.emit_operand(builder, &Operand::Local(slot), Type::int(), function, slots)?;
        let value_slot = slots.get(value.index()).copied().ok_or_else(|| {
            CodegenError::Unsupported("writeback value local is out of range".to_owned())
        })?;
        let value_addr = builder.ins().stack_addr(types::I64, value_slot, 0);
        let layout = slot_layout(value_ty).map_err(|error| {
            CodegenError::Unsupported(format!("invalid writeback element type: {error}"))
        })?;
        let elem_size = builder.ins().iconst(types::I64, layout.size as i64);
        let (desc_ptr, desc_len) = self.collection_descriptor_ref(builder, value_ty)?;
        let desc_len_value = builder.ins().iconst(types::I64, desc_len);
        match source {
            yom_mir::IterSourceKind::Array { length } => {
                let length_value = builder.ins().iconst(types::I64, length as i64);
                let func_id = self.runtime.array_write_back;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                builder.ins().call(
                    func,
                    &[
                        root_value,
                        length_value,
                        slot_value,
                        value_addr,
                        elem_size,
                        desc_ptr,
                        desc_len_value,
                    ],
                );
            }
            yom_mir::IterSourceKind::List => {
                let func_id = self.runtime.list_write_back;
                let func = self.module.declare_func_in_func(func_id, builder.func);
                builder.ins().call(
                    func,
                    &[
                        root_value,
                        slot_value,
                        value_addr,
                        elem_size,
                        desc_ptr,
                        desc_len_value,
                    ],
                );
            }
            yom_mir::IterSourceKind::MapKeys | yom_mir::IterSourceKind::Set => {
                return Err(CodegenError::Unsupported(
                    "writeback is not valid for Map/Set iteration".to_owned(),
                ));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_collection_call(
        &mut self,
        builder: &mut FunctionBuilder,
        function: &MirFunction,
        dest: Option<LocalId>,
        op: CollectionOp,
        hash: Option<SymbolId>,
        equals: Option<SymbolId>,
        copy_a: bool,
        copy_b: bool,
        args: &[Operand],
        span: SourceSpan,
        slots: &[StackSlot],
    ) -> Result<(), CodegenError> {
        let collection_ty = if op == CollectionOp::New {
            let dest = dest.ok_or_else(|| {
                CodegenError::Unsupported("collection constructor has no destination".to_owned())
            })?;
            local_type(function, dest)?
        } else {
            let Some(Operand::Local(receiver)) = args.first() else {
                return Err(CodegenError::Unsupported(
                    "collection operation has no local receiver".to_owned(),
                ));
            };
            local_type(function, *receiver)?
        };
        let info = collection_info_for_type(self.mir, collection_ty).ok_or_else(|| {
            CodegenError::Unsupported(format!("missing collection metadata for `{collection_ty}`"))
        })?;
        let (line, column) = trap_location(self.sources, span);
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        let kind = info.kind;
        let element = info.element();
        let key_ty = info.key();
        let value_ty = info.value();
        let layout = |ty: Type| -> Result<(i64, i64, i64), CodegenError> {
            let layout = slot_layout(ty).map_err(|error| {
                CodegenError::Unsupported(format!("invalid collection slot type `{ty}`: {error}"))
            })?;
            Ok((layout.size as i64, layout.align as i64, layout.size as i64))
        };
        let (elem_size_value, elem_align_value) = match element {
            Some(ty) => {
                let (size, align, _) = layout(ty)?;
                (
                    builder.ins().iconst(types::I64, size),
                    builder.ins().iconst(types::I64, align),
                )
            }
            None => {
                let zero = builder.ins().iconst(types::I64, 0);
                (zero, zero)
            }
        };
        let (key_size_value, key_align_value) = match key_ty {
            Some(ty) => {
                let (size, align, _) = layout(ty)?;
                (
                    builder.ins().iconst(types::I64, size),
                    builder.ins().iconst(types::I64, align),
                )
            }
            None => {
                let zero = builder.ins().iconst(types::I64, 0);
                (zero, zero)
            }
        };
        let (value_size_value, value_align_value) = match value_ty {
            Some(ty) => {
                let (size, align, _) = layout(ty)?;
                (
                    builder.ins().iconst(types::I64, size),
                    builder.ins().iconst(types::I64, align),
                )
            }
            None => {
                let zero = builder.ins().iconst(types::I64, 0);
                (zero, zero)
            }
        };
        let receiver = |this: &mut Self,
                        builder: &mut FunctionBuilder|
         -> Result<CraneliftValue, CodegenError> {
            let Some(first) = args.first() else {
                return Err(CodegenError::Unsupported(
                    "collection operation has no receiver".to_owned(),
                ));
            };
            this.emit_operand(builder, first, collection_ty, function, slots)
        };
        let descriptor_pair = |this: &mut Self,
                               builder: &mut FunctionBuilder,
                               ty: Type|
         -> Result<(CraneliftValue, CraneliftValue), CodegenError> {
            let (ptr, len) = this.collection_descriptor_ref(builder, ty)?;
            let len = builder.ins().iconst(types::I64, len);
            Ok((ptr, len))
        };
        match op {
            CollectionOp::New => {
                let dest = dest.expect("checked destination");
                let (new_id, _kind) = match kind {
                    CollectionKind::List => (self.runtime.list_new, CollectionKind::List),
                    CollectionKind::Map => (self.runtime.map_new, CollectionKind::Map),
                    CollectionKind::Set => (self.runtime.set_new, CollectionKind::Set),
                };
                let new_fn = self.module.declare_func_in_func(new_id, builder.func);
                let call = builder.ins().call(new_fn, &[line_value, column_value]);
                let handle = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("collection constructor returned no value".to_owned())
                })?;
                store_local(builder, dest, slots, handle)
            }
            CollectionOp::Len => {
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let len_id = match kind {
                    CollectionKind::List => self.runtime.list_len,
                    CollectionKind::Map => self.runtime.map_len,
                    CollectionKind::Set => self.runtime.set_len,
                };
                let len_fn = self.module.declare_func_in_func(len_id, builder.func);
                let call = builder.ins().call(len_fn, &[handle]);
                let len = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("collection length returned no value".to_owned())
                })?;
                store_local(builder, dest, slots, len)
            }
            CollectionOp::IsEmpty => {
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let len_id = match kind {
                    CollectionKind::List => self.runtime.list_len,
                    CollectionKind::Map => self.runtime.map_len,
                    CollectionKind::Set => self.runtime.set_len,
                };
                let len_fn = self.module.declare_func_in_func(len_id, builder.func);
                let call = builder.ins().call(len_fn, &[handle]);
                let len = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("collection length returned no value".to_owned())
                })?;
                let empty = builder.ins().icmp_imm_s(IntCC::Equal, len, 0);
                store_local(builder, dest, slots, empty)
            }
            CollectionOp::Clear => {
                let handle = receiver(self, builder)?;
                match kind {
                    CollectionKind::List => {
                        let element = element.ok_or_else(|| {
                            CodegenError::Unsupported("List has no element type".to_owned())
                        })?;
                        let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                        let clear_fn = self
                            .module
                            .declare_func_in_func(self.runtime.list_clear, builder.func);
                        builder.ins().call(
                            clear_fn,
                            &[
                                handle,
                                elem_size_value,
                                elem_align_value,
                                desc_ptr,
                                desc_len,
                            ],
                        );
                    }
                    CollectionKind::Map => {
                        let key = key_ty.ok_or_else(|| {
                            CodegenError::Unsupported("Map has no key type".to_owned())
                        })?;
                        let value = value_ty.ok_or_else(|| {
                            CodegenError::Unsupported("Map has no value type".to_owned())
                        })?;
                        let (kp, kl) = descriptor_pair(self, builder, key)?;
                        let (vp, vl) = descriptor_pair(self, builder, value)?;
                        let clear_fn = self
                            .module
                            .declare_func_in_func(self.runtime.map_clear, builder.func);
                        builder.ins().call(
                            clear_fn,
                            &[
                                handle,
                                key_size_value,
                                key_align_value,
                                value_size_value,
                                value_align_value,
                                kp,
                                kl,
                                vp,
                                vl,
                            ],
                        );
                    }
                    CollectionKind::Set => {
                        let element = element.ok_or_else(|| {
                            CodegenError::Unsupported("Set has no element type".to_owned())
                        })?;
                        let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                        let clear_fn = self
                            .module
                            .declare_func_in_func(self.runtime.set_clear, builder.func);
                        builder.ins().call(
                            clear_fn,
                            &[
                                handle,
                                elem_size_value,
                                elem_align_value,
                                desc_ptr,
                                desc_len,
                            ],
                        );
                    }
                }
                Ok(())
            }
            CollectionOp::ListPush => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let handle = receiver(self, builder)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[1], element, function, slots)?;
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let copy_flag = builder.ins().iconst(types::I64, i64::from(copy_a));
                let push_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_push, builder.func);
                builder.ins().call(
                    push_fn,
                    &[
                        handle,
                        value_addr,
                        elem_size_value,
                        elem_align_value,
                        copy_flag,
                        desc_ptr,
                        desc_len,
                        line_value,
                        column_value,
                    ],
                );
                Ok(())
            }
            CollectionOp::ListPop => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let pop_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_pop, builder.func);
                let call = builder
                    .ins()
                    .call(pop_fn, &[handle, out_addr, elem_size_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_pop returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder, dest, dest_ty, out_slot, status, element, "List.pop", span, slots,
                )
            }
            CollectionOp::ListRemoveAt => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let remove_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_remove_at, builder.func);
                let call = builder
                    .ins()
                    .call(remove_fn, &[handle, index, out_addr, elem_size_value]);
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_remove_at returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    element,
                    "List.remove_at",
                    span,
                    slots,
                )
            }
            CollectionOp::ListInsert => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[2], element, function, slots)?;
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let copy_flag = builder.ins().iconst(types::I64, i64::from(copy_a));
                let insert_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_insert, builder.func);
                let call = builder.ins().call(
                    insert_fn,
                    &[
                        handle,
                        index,
                        value_addr,
                        elem_size_value,
                        elem_align_value,
                        copy_flag,
                        desc_ptr,
                        desc_len,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_insert returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
            CollectionOp::ListGetCopy => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let get_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_get_copy, builder.func);
                let call = builder.ins().call(
                    get_fn,
                    &[
                        handle,
                        index,
                        out_addr,
                        elem_size_value,
                        desc_ptr,
                        desc_len,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_get_copy returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    element,
                    "List.get_copy",
                    span,
                    slots,
                )
            }
            CollectionOp::ListSetCopy => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let index = self.emit_operand(builder, &args[1], Type::int(), function, slots)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[2], element, function, slots)?;
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let set_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_set_copy, builder.func);
                let call = builder.ins().call(
                    set_fn,
                    &[
                        handle,
                        index,
                        value_addr,
                        elem_size_value,
                        desc_ptr,
                        desc_len,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_set_copy returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
            CollectionOp::ListContains => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("List has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[1], element, function, slots)?;
                let callback_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    element,
                    equals,
                    "List.contains",
                )?;
                let contains_fn = self
                    .module
                    .declare_func_in_func(self.runtime.list_contains, builder.func);
                let call = builder.ins().call(
                    contains_fn,
                    &[handle, value_addr, elem_size_value, callback_addr],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_list_contains returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
            CollectionOp::MapInsert => {
                let key = key_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no key type".to_owned()))?;
                let value = value_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no value type".to_owned()))?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let key_addr =
                    self.collection_value_addr(builder, &args[1], key, function, slots)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[2], value, function, slots)?;
                let (kp, kl) = descriptor_pair(self, builder, key)?;
                let (vp, vl) = descriptor_pair(self, builder, value)?;
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    key,
                    hash,
                    "Map.insert",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    key,
                    equals,
                    "Map.insert",
                )?;
                let copy_key = builder.ins().iconst(types::I64, i64::from(copy_a));
                let copy_value = builder.ins().iconst(types::I64, i64::from(copy_b));
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let insert_fn = self
                    .module
                    .declare_func_in_func(self.runtime.map_insert, builder.func);
                let call = builder.ins().call(
                    insert_fn,
                    &[
                        handle,
                        key_addr,
                        value_addr,
                        key_size_value,
                        key_align_value,
                        value_size_value,
                        value_align_value,
                        copy_key,
                        copy_value,
                        kp,
                        kl,
                        vp,
                        vl,
                        hash_addr,
                        eq_addr,
                        out_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_map_insert returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    value,
                    "Map.insert",
                    span,
                    slots,
                )
            }
            CollectionOp::MapRemove => {
                let key = key_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no key type".to_owned()))?;
                let value = value_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no value type".to_owned()))?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let key_addr =
                    self.collection_value_addr(builder, &args[1], key, function, slots)?;
                let (kp, kl) = descriptor_pair(self, builder, key)?;
                let (vp, vl) = descriptor_pair(self, builder, value)?;
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    key,
                    hash,
                    "Map.remove",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    key,
                    equals,
                    "Map.remove",
                )?;
                let copy_key = builder.ins().iconst(types::I64, i64::from(copy_a));
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let remove_fn = self
                    .module
                    .declare_func_in_func(self.runtime.map_remove, builder.func);
                let call = builder.ins().call(
                    remove_fn,
                    &[
                        handle,
                        key_addr,
                        key_size_value,
                        key_align_value,
                        copy_key,
                        kp,
                        kl,
                        value_size_value,
                        value_align_value,
                        vp,
                        vl,
                        hash_addr,
                        eq_addr,
                        out_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_map_remove returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    value,
                    "Map.remove",
                    span,
                    slots,
                )
            }
            CollectionOp::MapContainsKey => {
                let key = key_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no key type".to_owned()))?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let key_addr =
                    self.collection_value_addr(builder, &args[1], key, function, slots)?;
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    key,
                    hash,
                    "Map.contains_key",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    key,
                    equals,
                    "Map.contains_key",
                )?;
                let contains_fn = self
                    .module
                    .declare_func_in_func(self.runtime.map_contains_key, builder.func);
                let call = builder.ins().call(
                    contains_fn,
                    &[
                        handle,
                        key_addr,
                        key_size_value,
                        key_align_value,
                        hash_addr,
                        eq_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_map_contains_key returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
            CollectionOp::MapGetCopy => {
                let key = key_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no key type".to_owned()))?;
                let value = value_ty
                    .ok_or_else(|| CodegenError::Unsupported("Map has no value type".to_owned()))?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let key_addr =
                    self.collection_value_addr(builder, &args[1], key, function, slots)?;
                let (vp, vl) = descriptor_pair(self, builder, value)?;
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    key,
                    hash,
                    "Map.get_copy",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    key,
                    equals,
                    "Map.get_copy",
                )?;
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let get_fn = self
                    .module
                    .declare_func_in_func(self.runtime.map_get_copy, builder.func);
                let call = builder.ins().call(
                    get_fn,
                    &[
                        handle,
                        key_addr,
                        key_size_value,
                        key_align_value,
                        value_size_value,
                        value_align_value,
                        vp,
                        vl,
                        hash_addr,
                        eq_addr,
                        out_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_map_get_copy returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    value,
                    "Map.get_copy",
                    span,
                    slots,
                )
            }
            CollectionOp::SetInsert => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("Set has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[1], element, function, slots)?;
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let copy_flag = builder.ins().iconst(types::I64, i64::from(copy_a));
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    element,
                    hash,
                    "Set.insert",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    element,
                    equals,
                    "Set.insert",
                )?;
                let insert_fn = self
                    .module
                    .declare_func_in_func(self.runtime.set_insert, builder.func);
                let call = builder.ins().call(
                    insert_fn,
                    &[
                        handle,
                        value_addr,
                        elem_size_value,
                        elem_align_value,
                        copy_flag,
                        desc_ptr,
                        desc_len,
                        hash_addr,
                        eq_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_set_insert returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
            CollectionOp::SetRemove => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("Set has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[1], element, function, slots)?;
                let (desc_ptr, desc_len) = descriptor_pair(self, builder, element)?;
                let copy_flag = builder.ins().iconst(types::I64, i64::from(copy_a));
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    element,
                    hash,
                    "Set.remove",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    element,
                    equals,
                    "Set.remove",
                )?;
                let (out_slot, out_addr) = self.collection_out_slot(builder);
                let remove_fn = self
                    .module
                    .declare_func_in_func(self.runtime.set_remove, builder.func);
                let call = builder.ins().call(
                    remove_fn,
                    &[
                        handle,
                        value_addr,
                        elem_size_value,
                        elem_align_value,
                        copy_flag,
                        desc_ptr,
                        desc_len,
                        hash_addr,
                        eq_addr,
                        out_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_set_remove returned no status".to_owned())
                })?;
                let dest_ty = local_type(function, dest)?;
                self.emit_collection_option_result(
                    builder,
                    dest,
                    dest_ty,
                    out_slot,
                    status,
                    element,
                    "Set.remove",
                    span,
                    slots,
                )
            }
            CollectionOp::SetContains => {
                let element = element.ok_or_else(|| {
                    CodegenError::Unsupported("Set has no element type".to_owned())
                })?;
                let dest = dest.unwrap();
                let handle = receiver(self, builder)?;
                let value_addr =
                    self.collection_value_addr(builder, &args[1], element, function, slots)?;
                let hash_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Hash,
                    element,
                    hash,
                    "Set.contains",
                )?;
                let eq_addr = self.collection_callback_addr(
                    builder,
                    CollectionCallbackKind::Equals,
                    element,
                    equals,
                    "Set.contains",
                )?;
                let contains_fn = self
                    .module
                    .declare_func_in_func(self.runtime.set_contains, builder.func);
                let call = builder.ins().call(
                    contains_fn,
                    &[
                        handle,
                        value_addr,
                        elem_size_value,
                        elem_align_value,
                        hash_addr,
                        eq_addr,
                        line_value,
                        column_value,
                    ],
                );
                let status = *builder.inst_results(call).first().ok_or_else(|| {
                    CodegenError::Unsupported("yom_set_contains returned no status".to_owned())
                })?;
                let flag = builder.ins().icmp_imm_s(IntCC::NotEqual, status, 0);
                store_local(builder, dest, slots, flag)
            }
        }
    }

    fn emit_alloc(
        &mut self,
        builder: &mut FunctionBuilder,
        layout: Layout,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        let (line, column) = trap_location(self.sources, span);
        let size = builder.ins().iconst(types::I64, layout.size as i64);
        let align = builder.ins().iconst(types::I64, layout.align as i64);
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        let alloc = self
            .module
            .declare_func_in_func(self.runtime.alloc, builder.func);
        let call = builder
            .ins()
            .call(alloc, &[size, align, line_value, column_value]);
        builder
            .inst_results(call)
            .first()
            .copied()
            .ok_or_else(|| CodegenError::Unsupported("yom_alloc returned no value".to_owned()))
    }

    fn emit_clone(
        &mut self,
        builder: &mut FunctionBuilder,
        value: CraneliftValue,
        ty: Type,
        span: SourceSpan,
    ) -> Result<CraneliftValue, CodegenError> {
        // ADR-031: `Child` is never cloneable, directly or
        // transitively inside an aggregate (a struct field, an
        // `Option`/`Result` payload or a nested aggregate), and
        // there is no clone runtime symbol for it. Reject here,
        // before any descriptor lookup, so the `Copy` heap path,
        // the `Clone` instruction and `clone(...)` calls all
        // fail identically even if forged MIR reached emission;
        // the verifier rejects the same shapes earlier.
        if type_contains_child(self.mir, ty) {
            return Err(CodegenError::Unsupported(format!(
                "type `{ty}` contains `Child`, which cannot be cloned"
            )));
        }
        let Some(&data_id) = self.descriptors.get(&ty) else {
            return Ok(value);
        };
        let (line, column) = trap_location(self.sources, span);
        let desc_global = self.module.declare_data_in_func(data_id, builder.func);
        let desc = builder.ins().symbol_value(types::I64, desc_global);
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        let clone = self
            .module
            .declare_func_in_func(self.runtime.clone_value, builder.func);
        let call = builder
            .ins()
            .call(clone, &[value, desc, line_value, column_value]);
        builder.inst_results(call).first().copied().ok_or_else(|| {
            CodegenError::Unsupported("yom_clone_value returned no value".to_owned())
        })
    }

    fn emit_drop_value(
        &mut self,
        builder: &mut FunctionBuilder,
        value: CraneliftValue,
        ty: Type,
        _span: SourceSpan,
    ) -> Result<(), CodegenError> {
        // ADR-031: a direct `Child` owner drops through its
        // dedicated destructor `yom_child_drop` (close owned
        // pipes, terminate a still-live direct child, reap if
        // unreaped), never through the generic descriptor clone/
        // drop dispatch. A `Child` nested in an aggregate still
        // drops through the descriptor leaf (kind 9 below), which
        // the runtime routes to the same destructor; direct
        // drops do not depend on that routing.
        if ty == Type::Child {
            let drop_fn = self
                .module
                .declare_func_in_func(self.runtime.child_drop, builder.func);
            builder.ins().call(drop_fn, &[value]);
            return Ok(());
        }
        let Some(&data_id) = self.descriptors.get(&ty) else {
            return Ok(());
        };
        let desc_global = self.module.declare_data_in_func(data_id, builder.func);
        let desc = builder.ins().symbol_value(types::I64, desc_global);
        let drop_fn = self
            .module
            .declare_func_in_func(self.runtime.drop_value, builder.func);
        builder.ins().call(drop_fn, &[value, desc]);
        Ok(())
    }

    fn emit_drop_if_nonnull(
        &mut self,
        builder: &mut FunctionBuilder,
        value: CraneliftValue,
        ty: Type,
        span: SourceSpan,
    ) -> Result<(), CodegenError> {
        // ADR-031: overwriting a `Child` field/element releases
        // the old handle through `yom_child_drop` like a direct
        // drop (see `emit_drop_value`), guarded by nonnull so a
        // never-initialized slot is left alone.
        if ty == Type::Child {
            let drop_block = builder.create_block();
            let continuation = builder.create_block();
            let nonnull = builder.ins().icmp_imm_s(IntCC::NotEqual, value, 0);
            builder
                .ins()
                .brif(nonnull, drop_block, &[], continuation, &[]);
            builder.switch_to_block(drop_block);
            let drop_fn = self
                .module
                .declare_func_in_func(self.runtime.child_drop, builder.func);
            builder.ins().call(drop_fn, &[value]);
            builder.ins().jump(continuation, &[]);
            builder.switch_to_block(continuation);
            let _ = span;
            return Ok(());
        }
        let Some(&data_id) = self.descriptors.get(&ty) else {
            return Ok(());
        };
        let drop_block = builder.create_block();
        let continuation = builder.create_block();
        let nonnull = builder.ins().icmp_imm_s(IntCC::NotEqual, value, 0);
        builder
            .ins()
            .brif(nonnull, drop_block, &[], continuation, &[]);
        builder.switch_to_block(drop_block);
        let desc_global = self.module.declare_data_in_func(data_id, builder.func);
        let desc = builder.ins().symbol_value(types::I64, desc_global);
        let drop_fn = self
            .module
            .declare_func_in_func(self.runtime.drop_value, builder.func);
        builder.ins().call(drop_fn, &[value, desc]);
        builder.ins().jump(continuation, &[]);
        builder.switch_to_block(continuation);
        let _ = span;
        Ok(())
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

    /// Emits one `ContractTrap` (ADR-025, P3.33): the unchanged
    /// fatal contract line is printed by
    /// `yom_contract_trap_details`, followed by the bounded opt-in
    /// detail line when the runtime environment selects it, and the
    /// process aborts in the runtime. Every scalar operand is
    /// sign/zero-extended to 64 bits at its declared width, so its
    /// signed bit pattern reaches the runtime losslessly for every
    /// integer type (including signed minimum and unsigned maximum);
    /// `unsigned_mask` bits 0-5 record which of the six value slots
    /// (left, right, the up-to-four inputs) are unsigned. Unused
    /// input slots are zero and the labels list is empty.
    #[allow(clippy::too_many_arguments)]
    fn emit_contract_trap_details(
        &mut self,
        builder: &mut FunctionBuilder,
        span: SourceSpan,
        kind: TrapKind,
        function_name_data: Option<DataId>,
        function: &MirFunction,
        slots: &[StackSlot],
        left: &Operand,
        right: &Operand,
        operand_ty: Type,
        inputs: &[yom_mir::ContractTrapInput],
    ) -> Result<(), CodegenError> {
        if !matches!(
            kind,
            TrapKind::PreconditionFailed | TrapKind::PostconditionFailed
        ) {
            return Err(CodegenError::Unsupported(format!(
                "contract trap kind {kind:?} may not carry detail"
            )));
        }
        let clause_code = contract_clause_code(kind).ok_or_else(|| {
            CodegenError::Unsupported(format!("trap kind {kind:?} is not a contract trap"))
        })?;
        let Some(name_data) = function_name_data else {
            return Err(CodegenError::Unsupported(
                "contract trap emitted outside a named module function".to_owned(),
            ));
        };
        let labels = inputs
            .iter()
            .map(|input| input.label.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let Some(&labels_data) = self.contract_detail_labels.get(&labels) else {
            return Err(CodegenError::Unsupported(
                "contract detail labels were not interned".to_owned(),
            ));
        };
        let (line, column) = trap_location(self.sources, span);
        let name_global = self.module.declare_data_in_func(name_data, builder.func);
        let name_pointer = builder.ins().symbol_value(types::I64, name_global);
        let labels_global = self.module.declare_data_in_func(labels_data, builder.func);
        let labels_pointer = builder.ins().symbol_value(types::I64, labels_global);
        let left_value =
            self.emit_contract_detail_value(builder, left, operand_ty, function, slots)?;
        let right_value =
            self.emit_contract_detail_value(builder, right, operand_ty, function, slots)?;
        let mut unsigned_mask: u64 = 0;
        if operand_ty
            .as_primitive()
            .is_some_and(|primitive| primitive.is_unsigned_integer())
        {
            unsigned_mask |= 0b11;
        }
        let mut input_values = Vec::with_capacity(inputs.len());
        for (index, input) in inputs.iter().enumerate() {
            if input
                .ty
                .as_primitive()
                .is_some_and(|primitive| primitive.is_unsigned_integer())
            {
                unsigned_mask |= 1u64 << (index + 2);
            }
            input_values.push(self.emit_contract_detail_value(
                builder,
                &input.operand,
                input.ty,
                function,
                slots,
            )?);
        }
        while input_values.len() < 4 {
            input_values.push(builder.ins().iconst(types::I64, 0));
        }
        let trap_ref = self
            .module
            .declare_func_in_func(self.runtime.contract_trap_details, builder.func);
        let kind_value = builder.ins().iconst(types::I64, clause_code);
        let line_value = builder.ins().iconst(types::I64, line);
        let column_value = builder.ins().iconst(types::I64, column);
        let mask_value = builder.ins().iconst(types::I64, unsigned_mask as i64);
        builder.ins().call(
            trap_ref,
            &[
                kind_value,
                name_pointer,
                line_value,
                column_value,
                labels_pointer,
                mask_value,
                left_value,
                right_value,
                input_values[0],
                input_values[1],
                input_values[2],
                input_values[3],
            ],
        );
        builder
            .ins()
            .trap(TrapCode::unwrap_user(trap_user_code(kind)));
        Ok(())
    }

    fn emit_contract_detail_value(
        &mut self,
        builder: &mut FunctionBuilder,
        operand: &Operand,
        ty: Type,
        function: &MirFunction,
        slots: &[StackSlot],
    ) -> Result<CraneliftValue, CodegenError> {
        let primitive = ty.as_primitive().ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "contract detail operand type `{ty}` is not an integer primitive"
            ))
        })?;
        let raw = self.emit_operand(builder, operand, ty, function, slots)?;
        Ok(to_i64(builder, raw, primitive.is_signed_integer()))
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

fn collection_info_for_type(mir: &MirModule, ty: Type) -> Option<CollectionInfo> {
    let Type::Struct(symbol) = ty else {
        return None;
    };
    mir.structs
        .iter()
        .find(|structure| structure.symbol == symbol)
        .and_then(|structure| structure.collection.clone())
}

fn declare_collection_callbacks(
    module: &mut ObjectModule,
    target: Target,
    mir: &MirModule,
) -> Result<
    (
        HashMap<CollectionCallbackKey, CollectionCallback>,
        Vec<CollectionCallbackKey>,
    ),
    CodegenError,
> {
    let mut callbacks = HashMap::new();
    let mut order = Vec::new();
    let functions = mir
        .functions
        .iter()
        .chain(mir.tests.iter().map(|test| &test.function));
    for function in functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                let InstructionKind::Call {
                    target:
                        CallTarget::Collection {
                            op, hash, equals, ..
                        },
                    args,
                    ..
                } = &instruction.kind
                else {
                    continue;
                };
                if *op == CollectionOp::New {
                    continue;
                }
                let Some(Operand::Local(receiver)) = args.first() else {
                    continue;
                };
                let Some(receiver_ty) = function.locals.get(receiver.index()).map(|local| local.ty)
                else {
                    continue;
                };
                let Some(info) = collection_info_for_type(mir, receiver_ty) else {
                    continue;
                };
                let element = match info.kind {
                    CollectionKind::List => info.element(),
                    CollectionKind::Map | CollectionKind::Set => info.key().or(info.element()),
                };
                let Some(element) = element else {
                    continue;
                };
                let mut add = |kind: CollectionCallbackKind, symbol: SymbolId| {
                    let key = CollectionCallbackKey {
                        kind,
                        element,
                        target: symbol,
                    };
                    if callbacks.contains_key(&key) {
                        return Ok(());
                    }
                    let name = format!(
                        "yom_collection_cb_{}_{}",
                        order.len(),
                        match kind {
                            CollectionCallbackKind::Hash => "hash",
                            CollectionCallbackKind::Equals => "equals",
                        }
                    );
                    let mut signature = module.make_signature();
                    signature.call_conv = crate::call_conv_for_target(target);
                    let param_count = if kind == CollectionCallbackKind::Equals {
                        2
                    } else {
                        1
                    };
                    for _ in 0..param_count {
                        signature
                            .params
                            .push(cranelift_codegen::ir::AbiParam::new(types::I64));
                    }
                    signature
                        .returns
                        .push(cranelift_codegen::ir::AbiParam::new(types::I64));
                    let func_id = module
                        .declare_function(&name, Linkage::Local, &signature)
                        .map_err(|error| CodegenError::Module(error.to_string()))?;
                    callbacks.insert(
                        key,
                        CollectionCallback {
                            func_id,
                            kind,
                            element,
                            target: symbol,
                        },
                    );
                    order.push(key);
                    Ok(())
                };
                if op.needs_hash()
                    && let Some(symbol) = hash
                {
                    add(CollectionCallbackKind::Hash, *symbol)?;
                }
                if op.needs_equals()
                    && let Some(symbol) = equals
                {
                    add(CollectionCallbackKind::Equals, *symbol)?;
                }
            }
        }
    }
    Ok((callbacks, order))
}

fn is_heap_type(ty: Type) -> bool {
    // ADR-029: the sealed `Arguments`/`ProcessOutput` owners are heap
    // handles like `string`/`buffer`, so copies clone and owners drop
    // through their descriptors (leaves 6/7 below), including when
    // nested as the active payload of a `Result` enum. ADR-030:
    // `JsonValue` is a third sealed heap handle (leaf 8 below).
    // ADR-031: `Child` is a fourth sealed heap handle (drop-only
    // leaf 9 below): it is heap-typed so drops (direct and as an
    // overwritten aggregate field) reach the destructor and
    // descriptor collection sees it nested in aggregates, but
    // every clone path rejects it first (see `emit_clone`).
    matches!(
        ty,
        Type::Struct(_)
            | Type::Enum(_)
            | Type::Array { .. }
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Child
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

/// Returns whether `ty` is `Child` or contains it transitively
/// through struct fields, enum payloads (including nested
/// `Option`/`Result` shells) or array elements (ADR-031).
/// Recursive aggregates are visited once per type; a cycle back
/// to an already-seen type contributes no new `Child`.
fn type_contains_child(mir: &MirModule, ty: Type) -> bool {
    fn visit(mir: &MirModule, ty: Type, seen: &mut HashSet<Type>) -> bool {
        if ty == Type::Child {
            return true;
        }
        if !seen.insert(ty) {
            return false;
        }
        match ty {
            Type::Struct(symbol) => mir
                .structs
                .iter()
                .find(|structure| structure.symbol == symbol)
                .is_some_and(|structure| {
                    structure.collection.as_ref().is_some_and(|collection| {
                        collection
                            .arguments
                            .iter()
                            .any(|argument| visit(mir, *argument, seen))
                    }) || structure
                        .fields
                        .iter()
                        .any(|field| visit(mir, field.ty, seen))
                }),
            Type::Enum(symbol) => mir
                .enums
                .iter()
                .find(|enumeration| enumeration.symbol == symbol)
                .is_some_and(|enumeration| {
                    enumeration.variants.iter().any(|variant| {
                        variant
                            .payload
                            .iter()
                            .any(|field| visit(mir, field.ty, seen))
                    })
                }),
            Type::Array { element, .. } => visit(mir, element.to_type(), seen),
            _ => false,
        }
    }
    visit(mir, ty, &mut HashSet::new())
}

fn array_object_info(element_ty: Type, length: usize) -> Result<(usize, Type), CodegenError> {
    let element = match element_ty {
        Type::Primitive(primitive) if primitive != Primitive::Void => {
            ArrayElement::Primitive(primitive)
        }
        Type::Struct(symbol) => ArrayElement::Struct(symbol),
        _ => {
            return Err(CodegenError::Unsupported(format!(
                "unsupported array element type `{element_ty}`"
            )));
        }
    };
    let size = slot_layout(element_ty)
        .map_err(|error| {
            CodegenError::Unsupported(format!(
                "invalid array element storage layout for `{element_ty}`: {error}"
            ))
        })?
        .size;
    Ok((size, Type::Array { element, length }))
}

/// Materializes the `(line, column)` `i64` pair passed to the env
/// runtime helpers that can trap on allocation failure (all but
/// `Count`), at the operation call's span.
fn env_call_location(
    builder: &mut FunctionBuilder,
    sources: &SourceMap,
    span: SourceSpan,
) -> (CraneliftValue, CraneliftValue) {
    let (line, column) = trap_location(sources, span);
    (
        builder.ins().iconst(types::I64, line),
        builder.ins().iconst(types::I64, column),
    )
}

/// Creates one zero-initialized 8-byte out slot and returns it
/// with its address: for `yom_env_get`/`yom_fs_read_text` a
/// `char **` slot the runtime writes one newly owned string into
/// on success and clears on absence or error, and for the ADR-030
/// JSON helpers a `JsonValue **`, `char **` or `i64 *` slot with
/// the same clear-on-error contract, so pre-zeroing makes the
/// cleared state explicit on every path. The P5.14 process
/// helpers reuse the same slot for the `YomProcessOutput **`
/// run result and the `i64 *` termination detail. ADR-031
/// reuses it for the `YomChild **` spawn result, the `i64 *`
/// pump accepted count, and the `i32 *` finish/cancel kind tag
/// beside its `i64 *` detail (the runtime writes only the
/// tagged width; the slot is 8-byte aligned either way).
fn env_out_slot(builder: &mut FunctionBuilder) -> (StackSlot, CraneliftValue) {
    let out_slot = builder
        .func
        .create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
            8,
            3,
        ));
    let zero = builder.ins().iconst(types::I64, 0);
    builder.ins().stack_store(types::I64, zero, out_slot, 0);
    let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
    (out_slot, out_addr)
}

/// Resolved `Result[Arguments, EnvError]` shell facts for
/// `__env_args` emission (ADR-029): layouts, variant discriminants
/// and payload offsets, all read from the verified MIR enum metadata
/// (never from spelling or a codegen-side tag table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnvArgsShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `EnvError` enum allocation layout.
    env_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the `Arguments` handle.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `EnvError` shell.
    err_offset: usize,
    /// `EnvError.InvalidText` discriminant (tag 1 in the canonical
    /// layout the verifier enforces).
    invalid_text_discriminant: u32,
}

/// Resolved `Option[string]` shell facts for `__env_at` emission
/// (ADR-029), likewise read from the verified MIR metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnvAtShell {
    /// `Option` enum allocation layout.
    option_layout: Layout,
    /// `None` variant discriminant stored at offset 0.
    none_discriminant: u32,
    /// `Some` variant discriminant stored at offset 0.
    some_discriminant: u32,
    /// `Some` payload offset carrying the owned string handle.
    some_offset: usize,
}

/// Resolved `Result[Option[string], EnvError]` shell facts for
/// `__env_get` emission (ADR-029, P5.13): the outer result shell,
/// the nested `Option` shell its `Ok` payload carries, and the
/// `EnvError` shell its `Err` payload carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnvGetShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// Nested `Option` enum allocation layout.
    option_layout: Layout,
    /// `EnvError` enum allocation layout.
    env_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the `Option` shell.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `EnvError` shell.
    err_offset: usize,
    /// `None` variant discriminant stored at offset 0.
    none_discriminant: u32,
    /// `Some` variant discriminant stored at offset 0.
    some_discriminant: u32,
    /// `Some` payload offset carrying the owned string handle.
    some_offset: usize,
}

/// Resolved `Result[string, FileError]` shell facts for
/// `__fs_read_text` emission (ADR-029, P5.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FsReadShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `FileError` enum allocation layout.
    file_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the owned string handle.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `FileError` shell.
    err_offset: usize,
}

/// Resolved `Result[void, FileError]` shell facts for
/// `__fs_write_text` emission (ADR-029, P5.11): the `Ok` variant
/// is unit, so the shell carries no success payload offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FsWriteShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `FileError` enum allocation layout.
    file_error_layout: Layout,
    /// Unit `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `FileError` shell.
    err_offset: usize,
}

/// Resolved `Result[T, ProcessError]` shell facts for the
/// process run family (ADR-029, P5.14; `T` is `ProcessOutput`)
/// and, per ADR-031, `__process_spawn` (`T` is `Child`) and
/// `__process_pump` (`T` is `int`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessRunShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `ProcessError` enum allocation layout.
    process_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the `ProcessOutput` handle.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `ProcessError` shell.
    err_offset: usize,
}

/// Resolved `Termination` shell facts for `__process_status`
/// emission (ADR-029, P5.14): the allocation layout and, for
/// each payload-carrying variant, its discriminant (verified
/// equal to the runtime termination tag) and payload offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessStatusShell {
    /// `Termination` enum allocation layout.
    layout: Layout,
    /// `Exited` variant discriminant stored at offset 0.
    exited_discriminant: u32,
    /// `Exited` payload offset carrying the exit detail `int`.
    exited_offset: usize,
    /// `Signaled` variant discriminant stored at offset 0.
    signaled_discriminant: u32,
    /// `Signaled` payload offset carrying the signal detail `int`.
    signaled_offset: usize,
}

/// Resolved `Result[void, ProcessError]` shell facts for
/// `__process_close_stdin` emission (ADR-031): the `Ok` variant
/// is unit, so the shell carries no success payload offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessCloseStdinShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `ProcessError` enum allocation layout.
    process_error_layout: Layout,
    /// Unit `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `ProcessError` shell.
    err_offset: usize,
}

/// Resolved `Result[Termination, ProcessError]` shell facts for
/// `__process_finish` / `__process_cancel` emission (ADR-031):
/// the outer result shell plus the nested `Termination` shell
/// its `Ok` payload carries (the runtime `i32` kind tag is the
/// `Termination` variant discriminant, verified equal to its
/// canonical tag index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessFinishShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `ProcessError` enum allocation layout.
    process_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the `Termination` shell.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `ProcessError` shell.
    err_offset: usize,
    /// Nested `Termination` enum allocation layout.
    termination_layout: Layout,
    /// `Exited` variant discriminant stored at offset 0.
    exited_discriminant: u32,
    /// `Exited` payload offset carrying the exit detail `int`.
    exited_offset: usize,
    /// `Signaled` variant discriminant stored at offset 0.
    signaled_discriminant: u32,
    /// `Signaled` payload offset carrying the signal detail `int`.
    signaled_offset: usize,
}

/// Resolved `Result[T, JsonError]` shell facts shared by the
/// single-payload JSON results (ADR-030, P5.15): `Ok` carries
/// exactly the operation's payload type, `Err` carries the
/// canonical `JsonError` shell, and the `JsonError` facts needed
/// here are its layout and the checked common payload offset of
/// its six payload-carrying variants (tags 0-5, where `parse`
/// stores the detail offset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JsonResultShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `JsonError` enum allocation layout.
    json_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the success payload.
    ok_offset: usize,
    /// Resolved `Ok` payload type (the operation's success type).
    ok_payload_ty: Type,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `JsonError` shell.
    err_offset: usize,
    /// Checked common payload offset of `JsonError` tags 0-5.
    detail_offset: usize,
}

/// Resolved `JsonError` shell facts (ADR-030): allocation layout,
/// the checked common payload offset of tags 0-5, and the
/// `WrongKind` discriminant used for a present/absent outcome
/// that is neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JsonErrorShell {
    /// `JsonError` enum allocation layout.
    layout: Layout,
    /// Checked common payload offset of tags 0-5.
    detail_offset: usize,
    /// `JsonError.WrongKind` discriminant (tag 6).
    wrong_kind_discriminant: u32,
}

/// Resolved `Result[Option[JsonValue], JsonError]` shell facts
/// for `__json_field` / `__json_at` emission (ADR-030): the outer
/// result shell, the nested `Option[JsonValue]` shell its `Ok`
/// payload carries, and the `JsonError` shell its `Err` payload
/// carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JsonOptionResultShell {
    /// `Result` enum allocation layout.
    result_layout: Layout,
    /// `JsonError` enum allocation layout.
    json_error_layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the `Option` shell.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the `JsonError` shell.
    err_offset: usize,
    /// `JsonError.WrongKind` discriminant (tag 6).
    wrong_kind_discriminant: u32,
    /// Nested `Option` enum allocation layout.
    option_layout: Layout,
    /// `None` variant discriminant stored at offset 0.
    none_discriminant: u32,
    /// `Some` variant discriminant stored at offset 0.
    some_discriminant: u32,
    /// `Some` payload offset carrying the `JsonValue` handle.
    some_offset: usize,
}

/// Canonical `JsonError` variant names in tag order (ADR-030):
/// the runtime status tag of an error is the index in this list.
/// Tags 0-5 (`InvalidSyntax` through `InvalidText`) each carry
/// one `int` payload; tags 6-8 (`WrongKind`, `NotInteger`,
/// `OutOfRange`) are unit.
const JSON_ERROR_VARIANTS_IN_TAG_ORDER: [&str; 9] = [
    "InvalidSyntax",
    "TrailingData",
    "DuplicateKey",
    "InvalidUnicode",
    "LimitExceeded",
    "InvalidText",
    "WrongKind",
    "NotInteger",
    "OutOfRange",
];

/// Canonical `EnvError` variant names in tag order (ADR-029): the
/// runtime status tag of an error is the index in this list.
const ENV_ERROR_VARIANTS_IN_TAG_ORDER: [&str; 3] = ["InvalidName", "InvalidText", "Io"];

/// Canonical `FileError` variant names in tag order (ADR-029).
const FILE_ERROR_VARIANTS_IN_TAG_ORDER: [&str; 6] = [
    "InvalidPath",
    "NotFound",
    "PermissionDenied",
    "InvalidText",
    "TooLarge",
    "Io",
];

/// Canonical `ProcessError` variant names in tag order
/// (ADR-029, P5.14): the runtime `i32` status tag of an error
/// is the index in this list.
const PROCESS_ERROR_VARIANTS_IN_TAG_ORDER: [&str; 5] = [
    "InvalidPath",
    "InvalidArgument",
    "Launch",
    "Capture",
    "Wait",
];

/// Canonical `Termination` variant names in tag order
/// (ADR-029, P5.14): the runtime `i32` termination tag is the
/// index in this list, and each variant carries one `int`
/// payload (the exit code or signal number).
const TERMINATION_VARIANTS_IN_TAG_ORDER: [&str; 2] = ["Exited", "Signaled"];

/// Resolved canonical `Result[int, int]` shell facts for a native
/// foreign call destination (ADR-034): the enum allocation layout,
/// both variant discriminants, and both single-`int` payload
/// offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ForeignResultShell {
    /// `Result[int, int]` enum allocation layout.
    layout: Layout,
    /// `Ok` variant discriminant stored at offset 0.
    ok_discriminant: u32,
    /// `Ok` payload offset carrying the count.
    ok_offset: usize,
    /// `Err` variant discriminant stored at offset 0.
    err_discriminant: u32,
    /// `Err` payload offset carrying the error category.
    err_offset: usize,
}

/// Whether `symbol` is a complete ASCII C symbol matching
/// `yom_[a-z][a-z0-9_]*_v1_count` (ADR-034), checked bytewise so
/// malformed virtual-source text can never panic or reach Cranelift.
fn is_valid_foreign_symbol(symbol: &str) -> bool {
    let Some(middle) = symbol
        .strip_prefix("yom_")
        .and_then(|rest| rest.strip_suffix("_v1_count"))
    else {
        return false;
    };
    let mut bytes = middle.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Defense in depth for trusted Rust callers of the verifier.
fn foreign_symbol_text(
    symbol: &str,
    signature: yom_mir::ForeignSignature,
) -> Result<String, CodegenError> {
    if signature != yom_mir::ForeignSignature::LegacyCount {
        let prefix = if signature.detail_capacity().is_some() {
            "yni4_"
        } else if signature.capacity().is_some() {
            "yni3_"
        } else {
            "yni_"
        };
        // Scan once even when package or export names contain `_v1_`.
        if !symbol.strip_prefix(prefix).is_some_and(|s| {
            s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                && s.as_bytes()
                    .windows(5)
                    .any(|w| w.starts_with(b"_v1_") && w[4].is_ascii_lowercase())
        }) {
            return Err(CodegenError::Unsupported("invalid YNI symbol".into()));
        }
    } else if !is_valid_foreign_symbol(symbol) {
        return Err(CodegenError::Unsupported(format!(
            "foreign symbol text `{symbol}` is not a valid v1 count symbol"
        )));
    }
    Ok(symbol.to_owned())
}

/// Resolve the exact Result shell permitted by the verified signature.
fn resolve_foreign_result_shell(
    mir: &MirModule,
    dest_ty: Type,
    signature: yom_mir::ForeignSignature,
) -> Result<ForeignResultShell, CodegenError> {
    let result = mir_enum_for_type(mir, dest_ty, "foreign call result")?;
    if !result.is_foreign_result(signature) {
        return Err(CodegenError::Unsupported(format!(
            "foreign call destination enum `{}` does not match the declared Result shell",
            result.name
        )));
    }
    let ok_variant = env_variant(result, "Ok", "foreign call result")?;
    let err_variant = env_variant(result, "Err", "foreign call result")?;
    let ok_field = env_single_payload(ok_variant, "foreign call result")?;
    let err_field = env_single_payload(err_variant, "foreign call result")?;
    Ok(ForeignResultShell {
        layout: result.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
    })
}

/// Finds the variant named `name` in a verified enum shell, or an
/// internal unsupported error naming the missing variant.
fn env_variant<'a>(
    enumeration: &'a MirEnum,
    name: &str,
    owner: &str,
) -> Result<&'a MirVariant, CodegenError> {
    enumeration
        .variants
        .iter()
        .find(|variant| variant.name == name)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "{owner} enum `{}` has no `{name}` variant",
                enumeration.name
            ))
        })
}

/// Returns the single payload field of `variant`, rejecting unit and
/// multi-field shapes for the env shells.
fn env_single_payload<'a>(
    variant: &'a MirVariant,
    owner: &str,
) -> Result<&'a MirEnumField, CodegenError> {
    let [field] = variant.payload.as_slice() else {
        return Err(CodegenError::Unsupported(format!(
            "{owner} variant `{}` must have exactly one payload field",
            variant.name
        )));
    };
    Ok(field)
}

/// Requires `variant` to be a unit variant.
fn env_unit_variant(variant: &MirVariant, owner: &str) -> Result<(), CodegenError> {
    if variant.payload.is_empty() {
        Ok(())
    } else {
        Err(CodegenError::Unsupported(format!(
            "{owner} variant `{}` must be a unit variant",
            variant.name
        )))
    }
}

/// Resolves the `Result[Arguments, EnvError]` shell for an
/// `__env_args` destination from verified MIR metadata: `Ok` must
/// carry exactly one `Arguments` payload, `Err` exactly one
/// `EnvError` enum payload, and that enum must contain a unit
/// `InvalidText` variant (the sole failure the startup decode can
/// produce; `InvalidName` and `Io` are unreachable there).
fn resolve_env_args_shell(mir: &MirModule, dest_ty: Type) -> Result<EnvArgsShell, CodegenError> {
    let Type::Enum(result_symbol) = dest_ty else {
        return Err(CodegenError::Unsupported(format!(
            "`__env_args` destination type `{dest_ty}` is not a Result enum"
        )));
    };
    let result = mir
        .enums
        .iter()
        .find(|enumeration| enumeration.symbol == result_symbol)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!("missing metadata for result enum {result_symbol}"))
        })?;
    let ok_variant = env_variant(result, "Ok", "`__env_args` result")?;
    let ok_field = env_single_payload(ok_variant, "`__env_args` result")?;
    if ok_field.ty != Type::Arguments {
        return Err(CodegenError::Unsupported(format!(
            "`__env_args` `Ok` payload type `{}` is not `Arguments`",
            ok_field.ty
        )));
    }
    let err_variant = env_variant(result, "Err", "`__env_args` result")?;
    let err_field = env_single_payload(err_variant, "`__env_args` result")?;
    let Type::Enum(env_symbol) = err_field.ty else {
        return Err(CodegenError::Unsupported(format!(
            "`__env_args` `Err` payload type `{}` is not an enum",
            err_field.ty
        )));
    };
    let env_error = mir
        .enums
        .iter()
        .find(|enumeration| enumeration.symbol == env_symbol)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!("missing metadata for env error enum {env_symbol}"))
        })?;
    let invalid_text = env_variant(env_error, "InvalidText", "`__env_args` error")?;
    env_unit_variant(invalid_text, "`__env_args` error")?;
    Ok(EnvArgsShell {
        result_layout: result.layout,
        env_error_layout: env_error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
        invalid_text_discriminant: invalid_text.discriminant,
    })
}

/// Resolves the `Option[string]` shell for an `__env_at`
/// destination from verified MIR metadata: `None` must be unit and
/// `Some` must carry exactly one `string` payload.
struct CollectionOptionShell {
    layout: Layout,
    none_discriminant: u32,
    some_discriminant: u32,
    some_offset: usize,
}

fn resolve_option_payload_shell(
    mir: &MirModule,
    dest_ty: Type,
    payload: Type,
    owner: &str,
) -> Result<CollectionOptionShell, CodegenError> {
    let option = mir_enum_for_type(mir, dest_ty, owner)?;
    if !option.name.starts_with("Option[")
        || !option.name.ends_with(']')
        || option.name.starts_with("user.")
    {
        return Err(CodegenError::Unsupported(format!(
            "{owner} enum `{}` is not a canonical compiler Option specialization",
            option.name
        )));
    }
    let none_variant = env_variant(option, "None", owner)?;
    env_unit_variant(none_variant, owner)?;
    if none_variant.discriminant != 0 {
        return Err(CodegenError::Unsupported(format!(
            "{owner} `None` discriminant is not 0"
        )));
    }
    let some_variant = env_variant(option, "Some", owner)?;
    if some_variant.discriminant != 1 {
        return Err(CodegenError::Unsupported(format!(
            "{owner} `Some` discriminant is not 1"
        )));
    }
    let some_field = env_single_payload(some_variant, owner)?;
    if some_field.ty != payload {
        return Err(CodegenError::Unsupported(format!(
            "{owner} `Some` payload type `{}` is not `{payload}`",
            some_field.ty
        )));
    }
    Ok(CollectionOptionShell {
        layout: option.layout,
        none_discriminant: none_variant.discriminant,
        some_discriminant: some_variant.discriminant,
        some_offset: some_field.offset,
    })
}

fn resolve_env_at_shell(mir: &MirModule, dest_ty: Type) -> Result<EnvAtShell, CodegenError> {
    let Type::Enum(option_symbol) = dest_ty else {
        return Err(CodegenError::Unsupported(format!(
            "`__env_at` destination type `{dest_ty}` is not an Option enum"
        )));
    };
    let option = mir
        .enums
        .iter()
        .find(|enumeration| enumeration.symbol == option_symbol)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!("missing metadata for option enum {option_symbol}"))
        })?;
    let none_variant = env_variant(option, "None", "`__env_at` option")?;
    env_unit_variant(none_variant, "`__env_at` option")?;
    let some_variant = env_variant(option, "Some", "`__env_at` option")?;
    let some_field = env_single_payload(some_variant, "`__env_at` option")?;
    if some_field.ty != Type::primitive(Primitive::String) {
        return Err(CodegenError::Unsupported(format!(
            "`__env_at` `Some` payload type `{}` is not `string`",
            some_field.ty
        )));
    }
    Ok(EnvAtShell {
        option_layout: option.layout,
        none_discriminant: none_variant.discriminant,
        some_discriminant: some_variant.discriminant,
        some_offset: some_field.offset,
    })
}

/// Finds the verified enum metadata for the enum type `ty`, or an
/// internal unsupported error naming `owner` (the operation's
/// result, option or error payload position) when `ty` is not an
/// enum type or its metadata is missing.
fn mir_enum_for_type<'a>(
    mir: &'a MirModule,
    ty: Type,
    owner: &str,
) -> Result<&'a MirEnum, CodegenError> {
    let Type::Enum(symbol) = ty else {
        return Err(CodegenError::Unsupported(format!(
            "{owner} type `{ty}` is not an enum"
        )));
    };
    mir.enums
        .iter()
        .find(|enumeration| enumeration.symbol == symbol)
        .ok_or_else(|| {
            CodegenError::Unsupported(format!("missing metadata for {owner} enum {symbol}"))
        })
}

/// Requires every name in `expected_in_tag_order` to be present in
/// `enumeration` as a unit variant whose discriminant is exactly
/// its index in the list. That equality is what licenses emission
/// to store the runtime's nonnegative status tag directly as the
/// error discriminant: a lookalike enum with a renamed, missing,
/// payload-carrying or re-tagged variant is rejected here, before
/// any host call is emitted.
fn check_tagged_unit_variants(
    enumeration: &MirEnum,
    expected_in_tag_order: &[&str],
    owner: &str,
) -> Result<(), CodegenError> {
    for (tag, name) in expected_in_tag_order.iter().enumerate() {
        let variant = env_variant(enumeration, name, owner)?;
        env_unit_variant(variant, owner)?;
        let expected = u32::try_from(tag).map_err(|_| {
            CodegenError::Unsupported(format!(
                "{owner} has more variants than fit in a discriminant"
            ))
        })?;
        if variant.discriminant != expected {
            return Err(CodegenError::Unsupported(format!(
                "{owner} variant `{name}` discriminant {} is not its canonical tag {expected}",
                variant.discriminant
            )));
        }
    }
    Ok(())
}

/// Resolves the `Result[Option[string], EnvError]` shell for an
/// `__env_get` destination from verified MIR metadata: `Ok` must
/// carry exactly one nested `Option` enum payload (unit `None`,
/// `Some` of exactly one `string`), `Err` exactly one `EnvError`
/// enum payload, and that enum's canonical variants must be unit
/// with discriminants equal to their runtime tags.
fn resolve_env_get_shell(mir: &MirModule, dest_ty: Type) -> Result<EnvGetShell, CodegenError> {
    let result = mir_enum_for_type(mir, dest_ty, "`__env_get` result")?;
    let ok_variant = env_variant(result, "Ok", "`__env_get` result")?;
    let ok_field = env_single_payload(ok_variant, "`__env_get` result")?;
    let option = mir_enum_for_type(mir, ok_field.ty, "`__env_get` `Ok` payload")?;
    let none_variant = env_variant(option, "None", "`__env_get` option")?;
    env_unit_variant(none_variant, "`__env_get` option")?;
    let some_variant = env_variant(option, "Some", "`__env_get` option")?;
    let some_field = env_single_payload(some_variant, "`__env_get` option")?;
    if some_field.ty != Type::primitive(Primitive::String) {
        return Err(CodegenError::Unsupported(format!(
            "`__env_get` `Some` payload type `{}` is not `string`",
            some_field.ty
        )));
    }
    let err_variant = env_variant(result, "Err", "`__env_get` result")?;
    let err_field = env_single_payload(err_variant, "`__env_get` result")?;
    let env_error = mir_enum_for_type(mir, err_field.ty, "`__env_get` `Err` payload")?;
    check_tagged_unit_variants(
        env_error,
        &ENV_ERROR_VARIANTS_IN_TAG_ORDER,
        "`__env_get` error",
    )?;
    Ok(EnvGetShell {
        result_layout: result.layout,
        option_layout: option.layout,
        env_error_layout: env_error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
        none_discriminant: none_variant.discriminant,
        some_discriminant: some_variant.discriminant,
        some_offset: some_field.offset,
    })
}

/// Resolves the `Result[string, FileError]` shell for a
/// `__fs_read_text` destination from verified MIR metadata: `Ok`
/// must carry exactly one `string` payload, `Err` exactly one
/// `FileError` enum payload, and that enum's canonical variants
/// must be unit with discriminants equal to their runtime tags.
#[cfg(test)]
fn resolve_fs_read_text_shell(mir: &MirModule, dest_ty: Type) -> Result<FsReadShell, CodegenError> {
    resolve_fs_read_shell(mir, dest_ty, Primitive::String)
}
fn resolve_fs_read_shell(
    mir: &MirModule,
    dest_ty: Type,
    payload: Primitive,
) -> Result<FsReadShell, CodegenError> {
    let result = mir_enum_for_type(mir, dest_ty, "file read result")?;
    let ok_variant = env_variant(result, "Ok", "file read result")?;
    let ok_field = env_single_payload(ok_variant, "file read result")?;
    if ok_field.ty != Type::primitive(payload) {
        return Err(CodegenError::Unsupported(format!(
            "file read `Ok` payload type `{}` is not `{}`",
            ok_field.ty,
            Type::primitive(payload)
        )));
    }
    let err_variant = env_variant(result, "Err", "file read result")?;
    let err_field = env_single_payload(err_variant, "file read result")?;
    let file_error = mir_enum_for_type(mir, err_field.ty, "file read `Err` payload")?;
    check_tagged_unit_variants(
        file_error,
        &FILE_ERROR_VARIANTS_IN_TAG_ORDER,
        "file read error",
    )?;
    Ok(FsReadShell {
        result_layout: result.layout,
        file_error_layout: file_error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
    })
}

/// Resolves the `Result[void, FileError]` shell for a
/// `__fs_write_text` destination from verified MIR metadata:
/// `Ok` must be the unit success variant (a `void` success
/// contributes no payload field), `Err` must carry exactly one
/// `FileError` enum payload, and that enum's canonical variants
/// must be unit with discriminants equal to their runtime tags.
fn resolve_fs_write_shell(mir: &MirModule, dest_ty: Type) -> Result<FsWriteShell, CodegenError> {
    let result = mir_enum_for_type(mir, dest_ty, "`__fs_write_text` result")?;
    let ok_variant = env_variant(result, "Ok", "`__fs_write_text` result")?;
    env_unit_variant(ok_variant, "`__fs_write_text` result")?;
    let err_variant = env_variant(result, "Err", "`__fs_write_text` result")?;
    let err_field = env_single_payload(err_variant, "`__fs_write_text` result")?;
    let file_error = mir_enum_for_type(mir, err_field.ty, "`__fs_write_text` `Err` payload")?;
    check_tagged_unit_variants(
        file_error,
        &FILE_ERROR_VARIANTS_IN_TAG_ORDER,
        "`__fs_write_text` error",
    )?;
    Ok(FsWriteShell {
        result_layout: result.layout,
        file_error_layout: file_error.layout,
        ok_discriminant: ok_variant.discriminant,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
    })
}

/// Resolves the `Result[ProcessOutput, ProcessError]` shell
/// shared by the whole run family (`__process_run`,
/// `__process_run_with_limit`, `__process_run_streamed`) for a
/// destination from verified MIR metadata: `Ok` must carry
/// exactly one `ProcessOutput` payload, `Err` exactly one
/// `ProcessError` enum payload, and that enum's canonical
/// variants must be unit with discriminants equal to their
/// runtime `i32` status tags. `op` is the operation's private
/// spelling (backticked) for diagnostics.
fn resolve_process_run_shell(
    mir: &MirModule,
    dest_ty: Type,
    op: &str,
) -> Result<ProcessRunShell, CodegenError> {
    resolve_process_result_shell(mir, dest_ty, op, Type::ProcessOutput)
}

/// Resolves the `Result[Child, ProcessError]` shell for a
/// `__process_spawn` destination (ADR-031), exactly like the
/// run family shell except the `Ok` payload is the sealed
/// `Child` handle.
fn resolve_process_spawn_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<ProcessRunShell, CodegenError> {
    resolve_process_result_shell(mir, dest_ty, "`__process_spawn`", Type::Child)
}

/// Resolves a `Result[expected_ok, ProcessError]` shell for a
/// destination from verified MIR metadata (ADR-031 generalization
/// of the run-family shell, shared by `__process_spawn` with
/// `Child` and `__process_pump` with `int`): `Ok` must carry
/// exactly one payload of type `expected_ok`, `Err` exactly one
/// `ProcessError` enum payload, and that enum's canonical
/// variants must be unit with discriminants equal to their
/// runtime `i32` status tags. `op` is the operation's private
/// spelling (backticked) for diagnostics.
fn resolve_process_result_shell(
    mir: &MirModule,
    dest_ty: Type,
    op: &str,
    expected_ok: Type,
) -> Result<ProcessRunShell, CodegenError> {
    let result_owner = format!("{op} result");
    let result = mir_enum_for_type(mir, dest_ty, &result_owner)?;
    let ok_variant = env_variant(result, "Ok", &result_owner)?;
    let ok_field = env_single_payload(ok_variant, &result_owner)?;
    if ok_field.ty != expected_ok {
        return Err(CodegenError::Unsupported(format!(
            "{op} `Ok` payload type `{}` is not `{expected_ok}`",
            ok_field.ty
        )));
    }
    let err_variant = env_variant(result, "Err", &result_owner)?;
    let err_field = env_single_payload(err_variant, &result_owner)?;
    let process_error = mir_enum_for_type(mir, err_field.ty, &format!("{op} `Err` payload"))?;
    check_tagged_unit_variants(
        process_error,
        &PROCESS_ERROR_VARIANTS_IN_TAG_ORDER,
        &format!("{op} error"),
    )?;
    Ok(ProcessRunShell {
        result_layout: result.layout,
        process_error_layout: process_error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
    })
}

/// Resolves the `Result[void, ProcessError]` shell for a
/// `__process_close_stdin` destination (ADR-031): `Ok` must be
/// the unit success variant (a `void` success contributes no
/// payload field), `Err` exactly one `ProcessError` enum
/// payload, and that enum's canonical variants must be unit
/// with discriminants equal to their runtime `i32` status tags.
fn resolve_process_close_stdin_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<ProcessCloseStdinShell, CodegenError> {
    let owner = "`__process_close_stdin` result";
    let result = mir_enum_for_type(mir, dest_ty, owner)?;
    let ok_variant = env_variant(result, "Ok", owner)?;
    env_unit_variant(ok_variant, owner)?;
    let err_variant = env_variant(result, "Err", owner)?;
    let err_field = env_single_payload(err_variant, owner)?;
    let process_error =
        mir_enum_for_type(mir, err_field.ty, "`__process_close_stdin` `Err` payload")?;
    check_tagged_unit_variants(
        process_error,
        &PROCESS_ERROR_VARIANTS_IN_TAG_ORDER,
        "`__process_close_stdin` error",
    )?;
    Ok(ProcessCloseStdinShell {
        result_layout: result.layout,
        process_error_layout: process_error.layout,
        ok_discriminant: ok_variant.discriminant,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
    })
}

/// Resolves the `Result[Termination, ProcessError]` shell for a
/// `__process_finish` / `__process_cancel` destination
/// (ADR-031): `Ok` must carry exactly one payload resolving to
/// the canonical `Termination` shell (see
/// `resolve_termination_shell`), `Err` exactly one canonical
/// `ProcessError` enum payload. `op` is the operation's private
/// spelling (backticked) for diagnostics.
fn resolve_process_finish_shell(
    mir: &MirModule,
    dest_ty: Type,
    op: &str,
) -> Result<ProcessFinishShell, CodegenError> {
    let result_owner = format!("{op} result");
    let result = mir_enum_for_type(mir, dest_ty, &result_owner)?;
    let ok_variant = env_variant(result, "Ok", &result_owner)?;
    let ok_field = env_single_payload(ok_variant, &result_owner)?;
    let termination = resolve_termination_shell(mir, ok_field.ty, &format!("{op} `Ok` payload"))?;
    let err_variant = env_variant(result, "Err", &result_owner)?;
    let err_field = env_single_payload(err_variant, &result_owner)?;
    let process_error = mir_enum_for_type(mir, err_field.ty, &format!("{op} `Err` payload"))?;
    check_tagged_unit_variants(
        process_error,
        &PROCESS_ERROR_VARIANTS_IN_TAG_ORDER,
        &format!("{op} error"),
    )?;
    Ok(ProcessFinishShell {
        result_layout: result.layout,
        process_error_layout: process_error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
        termination_layout: termination.layout,
        exited_discriminant: termination.exited_discriminant,
        exited_offset: termination.exited_offset,
        signaled_discriminant: termination.signaled_discriminant,
        signaled_offset: termination.signaled_offset,
    })
}

/// Resolves the `Termination` shell for a `__process_status`
/// destination from verified MIR metadata (see
/// `resolve_termination_shell` for the canonical checks).
fn resolve_process_status_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<ProcessStatusShell, CodegenError> {
    resolve_termination_shell(mir, dest_ty, "`__process_status` result")
}

/// Resolves the canonical `Termination` shell for the enum type
/// `ty` from verified MIR metadata: `Exited` and
/// `Signaled` must each be present, carry exactly one `int`
/// payload, and have discriminants equal to their canonical
/// runtime tag indices (0 and 1). That equality is what
/// licenses emission to branch on the runtime `i32` tag and
/// store the detail at the checked payload offset of the
/// matched variant: a lookalike enum with a renamed, missing,
/// unit/wrong-typed/multi-field payload or re-tagged variant
/// is rejected here, before any host call is emitted. `owner`
/// names the operation result position (the `__process_status`
/// destination itself, or the `Ok` payload of a
/// `__process_finish`/`__process_cancel` result, ADR-031) for
/// diagnostics.
fn resolve_termination_shell(
    mir: &MirModule,
    ty: Type,
    owner: &str,
) -> Result<ProcessStatusShell, CodegenError> {
    let enumeration = mir_enum_for_type(mir, ty, owner)?;
    let mut exited: Option<(u32, usize)> = None;
    let mut signaled: Option<(u32, usize)> = None;
    for (tag, name) in TERMINATION_VARIANTS_IN_TAG_ORDER.iter().enumerate() {
        let variant = env_variant(enumeration, name, owner)?;
        let field = env_single_payload(variant, owner)?;
        if field.ty != Type::int() {
            return Err(CodegenError::Unsupported(format!(
                "{owner} variant `{name}` payload type `{}` is not `int`",
                field.ty
            )));
        }
        let expected = u32::try_from(tag).map_err(|_| {
            CodegenError::Unsupported(format!(
                "{owner} has more variants than fit in a discriminant"
            ))
        })?;
        if variant.discriminant != expected {
            return Err(CodegenError::Unsupported(format!(
                "{owner} variant `{name}` discriminant {} is not its canonical tag {expected}",
                variant.discriminant
            )));
        }
        if *name == "Exited" {
            exited = Some((variant.discriminant, field.offset));
        } else {
            signaled = Some((variant.discriminant, field.offset));
        }
    }
    let (exited_discriminant, exited_offset) = exited
        .ok_or_else(|| CodegenError::Unsupported(format!("{owner} has no `Exited` variant")))?;
    let (signaled_discriminant, signaled_offset) = signaled
        .ok_or_else(|| CodegenError::Unsupported(format!("{owner} has no `Signaled` variant")))?;
    Ok(ProcessStatusShell {
        layout: enumeration.layout,
        exited_discriminant,
        exited_offset,
        signaled_discriminant,
        signaled_offset,
    })
}

/// Resolves the canonical `JsonError` shell from verified MIR
/// metadata (ADR-030): exactly nine variants whose names in tag
/// order are [`JSON_ERROR_VARIANTS_IN_TAG_ORDER`], discriminants
/// exactly 0-8, tags 0-5 each carrying exactly one `int` payload
/// at the one checked payload offset (the enum's payload offset),
/// tags 6-8 unit, and the canonical layout (u32 tag at 0, `int`
/// payload at offset 8, size 16, alignment 8). That equality is
/// what licenses emission to store the runtime's nonnegative
/// status tag directly as the error discriminant and, for
/// `parse`, the detail offset at the checked payload offset: a
/// lookalike enum with a renamed, missing, payload-carrying,
/// re-tagged or re-laid-out variant is rejected here, before any
/// host call is emitted.
fn resolve_json_error_shell(
    mir: &MirModule,
    err_ty: Type,
    op: &str,
) -> Result<JsonErrorShell, CodegenError> {
    let owner = format!("{op} error");
    let enumeration = mir_enum_for_type(mir, err_ty, &format!("{op} `Err` payload"))?;
    let canonical = Layout { size: 16, align: 8 };
    if enumeration.layout != canonical {
        return Err(CodegenError::Unsupported(format!(
            "{owner} layout is `{}`/`{}`, not the canonical JsonError layout \
             (size 16, align 8)",
            enumeration.layout.size, enumeration.layout.align
        )));
    }
    if enumeration.payload_offset != 8 {
        return Err(CodegenError::Unsupported(format!(
            "{owner} payload offset {} is not the canonical offset 8",
            enumeration.payload_offset
        )));
    }
    if enumeration.variants.len() != JSON_ERROR_VARIANTS_IN_TAG_ORDER.len() {
        return Err(CodegenError::Unsupported(format!(
            "{owner} must have exactly {} variants, found {}",
            JSON_ERROR_VARIANTS_IN_TAG_ORDER.len(),
            enumeration.variants.len()
        )));
    }
    let mut detail_offset: Option<usize> = None;
    let mut wrong_kind_discriminant: Option<u32> = None;
    for (tag, name) in JSON_ERROR_VARIANTS_IN_TAG_ORDER.iter().enumerate() {
        let variant = env_variant(enumeration, name, &owner)?;
        let expected = u32::try_from(tag).map_err(|_| {
            CodegenError::Unsupported(format!(
                "{owner} has more variants than fit in a discriminant"
            ))
        })?;
        if variant.discriminant != expected {
            return Err(CodegenError::Unsupported(format!(
                "{owner} variant `{name}` discriminant {} is not its canonical tag {expected}",
                variant.discriminant
            )));
        }
        if tag < 6 {
            let field = env_single_payload(variant, &owner)?;
            if field.ty != Type::int() {
                return Err(CodegenError::Unsupported(format!(
                    "{owner} variant `{name}` payload type `{}` is not `int`",
                    field.ty
                )));
            }
            if field.offset != enumeration.payload_offset {
                return Err(CodegenError::Unsupported(format!(
                    "{owner} variant `{name}` payload offset {} is not the \
                     checked payload offset {}",
                    field.offset, enumeration.payload_offset
                )));
            }
            match detail_offset {
                None => detail_offset = Some(field.offset),
                Some(previous) if previous == field.offset => {}
                Some(previous) => {
                    return Err(CodegenError::Unsupported(format!(
                        "{owner} variant `{name}` payload offset {} disagrees with \
                         the checked payload offset {previous}",
                        field.offset
                    )));
                }
            }
        } else {
            env_unit_variant(variant, &owner)?;
            if *name == "WrongKind" {
                wrong_kind_discriminant = Some(variant.discriminant);
            }
        }
    }
    Ok(JsonErrorShell {
        layout: enumeration.layout,
        detail_offset: detail_offset.ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "{owner} has no payload-carrying variant to carry a detail offset"
            ))
        })?,
        wrong_kind_discriminant: wrong_kind_discriminant.ok_or_else(|| {
            CodegenError::Unsupported(format!("{owner} has no `WrongKind` variant"))
        })?,
    })
}

/// Resolves a single-payload `Result[T, JsonError]` shell for one
/// JSON operation from verified MIR metadata: `Ok` must carry
/// exactly one payload of type `expected_ok`, `Err` exactly one
/// canonical `JsonError` payload (see [`resolve_json_error_shell`]).
fn resolve_json_result_shell(
    mir: &MirModule,
    dest_ty: Type,
    op: &str,
    expected_ok: Type,
) -> Result<JsonResultShell, CodegenError> {
    let owner = format!("{op} result");
    let result = mir_enum_for_type(mir, dest_ty, &owner)?;
    let ok_variant = env_variant(result, "Ok", &owner)?;
    let ok_field = env_single_payload(ok_variant, &owner)?;
    if ok_field.ty != expected_ok {
        return Err(CodegenError::Unsupported(format!(
            "{owner} `Ok` payload type `{}` is not `{expected_ok}`",
            ok_field.ty
        )));
    }
    let err_variant = env_variant(result, "Err", &owner)?;
    let err_field = env_single_payload(err_variant, &owner)?;
    let error = resolve_json_error_shell(mir, err_field.ty, op)?;
    Ok(JsonResultShell {
        result_layout: result.layout,
        json_error_layout: error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        ok_payload_ty: ok_field.ty,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
        detail_offset: error.detail_offset,
    })
}

/// Resolves the `Result[JsonValue, JsonError]` shell for a
/// `__json_parse` destination from verified MIR metadata.
fn resolve_json_parse_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonResultShell, CodegenError> {
    resolve_json_result_shell(mir, dest_ty, "`__json_parse`", Type::JsonValue)
}

/// Resolves the `Result[string, JsonError]` shell for a
/// `__json_as_string` destination from verified MIR metadata.
fn resolve_json_as_string_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonResultShell, CodegenError> {
    resolve_json_result_shell(
        mir,
        dest_ty,
        "`__json_as_string`",
        Type::primitive(Primitive::String),
    )
}

/// Resolves the `Result[int, JsonError]` shell for a
/// `__json_as_int` destination from verified MIR metadata.
fn resolve_json_as_int_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonResultShell, CodegenError> {
    resolve_json_result_shell(mir, dest_ty, "`__json_as_int`", Type::int())
}

/// Resolves the `Result[bool, JsonError]` shell for a
/// `__json_as_bool` destination from verified MIR metadata.
fn resolve_json_as_bool_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonResultShell, CodegenError> {
    resolve_json_result_shell(mir, dest_ty, "`__json_as_bool`", Type::bool())
}

/// Resolves the `Result[Option[JsonValue], JsonError]` shell for
/// a `__json_field` / `__json_at` destination from verified MIR
/// metadata: `Ok` must carry exactly one nested
/// `Option[JsonValue]` payload (unit `None`, `Some` of exactly
/// one `JsonValue`), `Err` exactly one canonical `JsonError`
/// payload.
fn resolve_json_option_result_shell(
    mir: &MirModule,
    dest_ty: Type,
    op: &str,
) -> Result<JsonOptionResultShell, CodegenError> {
    let owner = format!("{op} result");
    let result = mir_enum_for_type(mir, dest_ty, &owner)?;
    let ok_variant = env_variant(result, "Ok", &owner)?;
    let ok_field = env_single_payload(ok_variant, &owner)?;
    let option_owner = format!("{op} `Ok` payload");
    let option = mir_enum_for_type(mir, ok_field.ty, &option_owner)?;
    let nested_owner = format!("{op} option");
    let none_variant = env_variant(option, "None", &nested_owner)?;
    env_unit_variant(none_variant, &nested_owner)?;
    let some_variant = env_variant(option, "Some", &nested_owner)?;
    let some_field = env_single_payload(some_variant, &nested_owner)?;
    if some_field.ty != Type::JsonValue {
        return Err(CodegenError::Unsupported(format!(
            "{nested_owner} `Some` payload type `{}` is not `JsonValue`",
            some_field.ty
        )));
    }
    let err_variant = env_variant(result, "Err", &owner)?;
    let err_field = env_single_payload(err_variant, &owner)?;
    let error = resolve_json_error_shell(mir, err_field.ty, op)?;
    Ok(JsonOptionResultShell {
        result_layout: result.layout,
        json_error_layout: error.layout,
        ok_discriminant: ok_variant.discriminant,
        ok_offset: ok_field.offset,
        err_discriminant: err_variant.discriminant,
        err_offset: err_field.offset,
        wrong_kind_discriminant: error.wrong_kind_discriminant,
        option_layout: option.layout,
        none_discriminant: none_variant.discriminant,
        some_discriminant: some_variant.discriminant,
        some_offset: some_field.offset,
    })
}

/// Resolves the `Result[Option[JsonValue], JsonError]` shell for
/// a `__json_field` destination from verified MIR metadata.
fn resolve_json_field_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonOptionResultShell, CodegenError> {
    resolve_json_option_result_shell(mir, dest_ty, "`__json_field`")
}

/// Resolves the `Result[Option[JsonValue], JsonError]` shell for
/// a `__json_at` destination from verified MIR metadata.
fn resolve_json_at_shell(
    mir: &MirModule,
    dest_ty: Type,
) -> Result<JsonOptionResultShell, CodegenError> {
    resolve_json_option_result_shell(mir, dest_ty, "`__json_at`")
}

fn field_offset(offset: usize) -> Result<i32, CodegenError> {
    i32::try_from(offset).map_err(|_| {
        CodegenError::Unsupported(format!(
            "physical field offset {offset} does not fit in an addressing immediate"
        ))
    })
}

fn load_local_raw(
    builder: &mut FunctionBuilder,
    local: LocalId,
    slots: &[StackSlot],
) -> Result<CraneliftValue, CodegenError> {
    let Some(slot) = slots.get(local.index()) else {
        return Err(CodegenError::Unsupported(format!(
            "undefined local {local}"
        )));
    };
    Ok(builder.ins().stack_load(types::I64, types::I64, *slot, 0))
}

fn write_u16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn write_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn descriptor_header(size: u32, align: u16, kind: u8, a: u32, b: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_u32(&mut bytes, size);
    write_u16(&mut bytes, align);
    bytes.push(kind);
    bytes.push(0);
    write_u32(&mut bytes, a);
    write_u32(&mut bytes, b);
    bytes
}

fn descriptor_u32(value: usize, field: &str) -> Result<u32, CodegenError> {
    u32::try_from(value).map_err(|_| {
        CodegenError::Unsupported(format!(
            "descriptor {field} value {value} does not fit in 32 bits"
        ))
    })
}

fn descriptor_u16(value: usize, field: &str) -> Result<u16, CodegenError> {
    u16::try_from(value).map_err(|_| {
        CodegenError::Unsupported(format!(
            "descriptor {field} value {value} does not fit in 16 bits"
        ))
    })
}

fn descriptor_bytes(mir: &MirModule, ty: Type) -> Result<Option<Vec<u8>>, CodegenError> {
    match ty {
        Type::Primitive(Primitive::String) => Ok(Some(descriptor_header(0, 0, 1, 0, 0))),
        Type::Primitive(Primitive::Buffer) => Ok(Some(descriptor_header(0, 0, 2, 0, 0))),
        // ADR-029 sealed-owner leaves: `Arguments` is descriptor
        // kind 6 and `ProcessOutput` is kind 7, mirroring the
        // string/buffer leaves (no inline size/alignment or child
        // records; the runtime owns the tracked storage behind each
        // handle). Struct (kind 3) and enum (kind 5) descriptors
        // nest these leaves for heap fields by recursing through
        // this function, so an active `Result` payload carrying a
        // sealed owner clones/drops through the matching leaf.
        // ADR-030: `JsonValue` is kind 8, routed by the runtime's
        // generic clone/drop dispatch to `yom_json_clone` /
        // `yom_json_drop`.
        Type::Arguments => Ok(Some(descriptor_header(0, 0, 6, 0, 0))),
        Type::ProcessOutput => Ok(Some(descriptor_header(0, 0, 7, 0, 0))),
        Type::JsonValue => Ok(Some(descriptor_header(0, 0, 8, 0, 0))),
        // ADR-031: `Child` is kind 9, a drop-only leaf mirroring
        // the other sealed leaves (no inline size/alignment or
        // child records). The runtime's generic drop dispatch
        // routes kind 9 to `yom_child_drop`, so a `Child` nested
        // in a struct/`Option`/`Result` aggregate still runs the
        // destructor when the aggregate drops; codegen rejects
        // every clone of a `Child`-containing type in
        // `emit_clone` before the generic clone helper (and
        // there is no clone symbol), so kind 9 is never cloned
        // from generated code. Direct `Child` drops call
        // `yom_child_drop` without a descriptor (see
        // `emit_drop_value`).
        Type::Child => Ok(Some(descriptor_header(0, 0, 9, 0, 0))),
        Type::Struct(symbol) => {
            let structure = mir
                .structs
                .iter()
                .find(|structure| structure.symbol == symbol)
                .ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "missing descriptor metadata for struct symbol {symbol}"
                    ))
                })?;
            if let Some(collection) = &structure.collection {
                let kind = match collection.kind {
                    CollectionKind::List => 10u8,
                    CollectionKind::Map => 11u8,
                    CollectionKind::Set => 12u8,
                };
                let slots: Vec<Type> = match collection.kind {
                    CollectionKind::List | CollectionKind::Set => {
                        vec![collection.element().ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "collection `{}` has no element type",
                                structure.name
                            ))
                        })?]
                    }
                    CollectionKind::Map => vec![
                        collection.key().ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "collection `{}` has no key type",
                                structure.name
                            ))
                        })?,
                        collection.value().ok_or_else(|| {
                            CodegenError::Unsupported(format!(
                                "collection `{}` has no value type",
                                structure.name
                            ))
                        })?,
                    ],
                };
                let mut bytes = descriptor_header(
                    0,
                    0,
                    kind,
                    descriptor_u32(slots.len(), "collection slot count")?,
                    0,
                );
                for slot_ty in slots {
                    let layout = slot_layout(slot_ty).map_err(|error| {
                        CodegenError::Unsupported(format!(
                            "invalid collection slot type `{slot_ty}`: {error}"
                        ))
                    })?;
                    let child = descriptor_bytes(mir, slot_ty)?.unwrap_or_default();
                    write_u32(
                        &mut bytes,
                        descriptor_u32(layout.size, "collection slot size")?,
                    );
                    write_u32(
                        &mut bytes,
                        descriptor_u32(layout.align, "collection slot alignment")?,
                    );
                    write_u32(
                        &mut bytes,
                        descriptor_u32(child.len(), "collection child descriptor length")?,
                    );
                    bytes.extend_from_slice(&child);
                }
                return Ok(Some(bytes));
            }
            let mut children = Vec::new();
            for field in structure.fields.iter().rev() {
                if let Some(child) = descriptor_bytes(mir, field.ty)? {
                    children.push((descriptor_u32(field.offset, "field offset")?, child));
                }
            }
            let mut bytes = descriptor_header(
                descriptor_u32(structure.layout.size, "struct size")?,
                descriptor_u16(structure.layout.align, "struct alignment")?,
                3,
                descriptor_u32(children.len(), "struct child count")?,
                0,
            );
            for (offset, child) in children {
                write_u32(&mut bytes, offset);
                write_u32(
                    &mut bytes,
                    descriptor_u32(child.len(), "child descriptor length")?,
                );
                bytes.extend_from_slice(&child);
            }
            Ok(Some(bytes))
        }
        Type::Enum(symbol) => {
            let enumeration = mir
                .enums
                .iter()
                .find(|enumeration| enumeration.symbol == symbol)
                .ok_or_else(|| {
                    CodegenError::Unsupported(format!(
                        "missing descriptor metadata for enum symbol {symbol}"
                    ))
                })?;
            // Kind 5 (ADR-012): header a=variant_count, b=0; variants in
            // declaration order as u32 discriminant, u32 child_count, then
            // (u32 offset, u32 desc_len, desc bytes) child records in
            // reverse payload order. Only heap-handle fields need child
            // descriptors, exactly like struct kind 3.
            let mut bytes = descriptor_header(
                descriptor_u32(enumeration.layout.size, "enum size")?,
                descriptor_u16(enumeration.layout.align, "enum alignment")?,
                5,
                descriptor_u32(enumeration.variants.len(), "enum variant count")?,
                0,
            );
            for variant in &enumeration.variants {
                let mut children = Vec::new();
                for field in variant.payload.iter().rev() {
                    if let Some(child) = descriptor_bytes(mir, field.ty)? {
                        children.push((descriptor_u32(field.offset, "field offset")?, child));
                    }
                }
                write_u32(&mut bytes, variant.discriminant);
                write_u32(
                    &mut bytes,
                    descriptor_u32(children.len(), "enum variant child count")?,
                );
                for (offset, child) in children {
                    write_u32(&mut bytes, offset);
                    write_u32(
                        &mut bytes,
                        descriptor_u32(child.len(), "child descriptor length")?,
                    );
                    bytes.extend_from_slice(&child);
                }
            }
            Ok(Some(bytes))
        }
        Type::Array { element, length } => {
            let element_ty = element.to_type();
            let element_layout = slot_layout(element_ty).map_err(|error| {
                CodegenError::Unsupported(format!(
                    "invalid array element storage layout for `{element_ty}`: {error}"
                ))
            })?;
            let layout = array_slot_layout(element, length).map_err(|error| {
                CodegenError::Unsupported(format!("invalid array storage layout: {error}"))
            })?;
            let child = descriptor_bytes(mir, element_ty)?.unwrap_or_default();
            let mut bytes = descriptor_header(
                descriptor_u32(layout.size, "array size")?,
                descriptor_u16(layout.align, "array alignment")?,
                4,
                descriptor_u32(element_layout.size, "array element stride")?,
                descriptor_u32(length, "array length")?,
            );
            write_u32(
                &mut bytes,
                descriptor_u32(child.len(), "child descriptor length")?,
            );
            bytes.extend_from_slice(&child);
            Ok(Some(bytes))
        }
        _ => Ok(None),
    }
}

fn collect_heap_types(mir: &MirModule, output: &mut Vec<Type>) {
    let mut seen = HashSet::new();
    fn add_type(mir: &MirModule, ty: Type, seen: &mut HashSet<Type>, output: &mut Vec<Type>) {
        if !is_heap_type(ty) || !seen.insert(ty) {
            return;
        }
        output.push(ty);
        match ty {
            Type::Struct(symbol) => {
                if let Some(structure) = mir.structs.iter().find(|s| s.symbol == symbol) {
                    if let Some(collection) = &structure.collection {
                        for argument in &collection.arguments {
                            add_type(mir, *argument, seen, output);
                        }
                    }
                    for field in &structure.fields {
                        add_type(mir, field.ty, seen, output);
                    }
                }
            }
            Type::Enum(symbol) => {
                if let Some(enumeration) = mir.enums.iter().find(|e| e.symbol == symbol) {
                    for variant in &enumeration.variants {
                        for field in &variant.payload {
                            add_type(mir, field.ty, seen, output);
                        }
                    }
                }
            }
            Type::Array { element, .. } => {
                add_type(mir, element.to_type(), seen, output);
            }
            _ => {}
        }
    }
    let functions = mir
        .functions
        .iter()
        .chain(mir.tests.iter().map(|test| &test.function));
    for function in functions {
        add_type(mir, function.return_type, &mut seen, output);
        for local in &function.locals {
            add_type(mir, local.ty, &mut seen, output);
        }
    }
    for structure in &mir.structs {
        for field in &structure.fields {
            add_type(mir, field.ty, &mut seen, output);
        }
    }
    for enumeration in &mir.enums {
        add_type(mir, Type::Enum(enumeration.symbol), &mut seen, output);
        for variant in &enumeration.variants {
            for field in &variant.payload {
                add_type(mir, field.ty, &mut seen, output);
            }
        }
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

/// Every distinct comma-separated `ContractTrap` label list in the
/// module, in first-encounter order (including the empty list used
/// by a detail with no inputs).
fn collect_contract_detail_label_sets(mir: &MirModule) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut sets = Vec::new();
    let functions = mir
        .functions
        .iter()
        .chain(mir.tests.iter().map(|test| &test.function));
    for function in functions {
        for block in &function.blocks {
            if let TerminatorKind::ContractTrap { inputs, .. } = &block.terminator.kind {
                let labels = inputs
                    .iter()
                    .map(|input| input.label.as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                if seen.insert(labels.clone()) {
                    sets.push(labels);
                }
            }
        }
    }
    sets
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
                    InstructionKind::MakeString { value, .. } => {
                        if seen.insert(value.clone()) {
                            strings.push(value.clone());
                        }
                    }
                    InstructionKind::Copy { source, .. }
                    | InstructionKind::Clone { source, .. } => {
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
                    InstructionKind::FieldLoad { object, .. } => {
                        push_operand_string(object, &mut seen, &mut strings);
                    }
                    InstructionKind::FieldStore { value, .. }
                    | InstructionKind::EnumFieldStore { value, .. } => {
                        push_operand_string(value, &mut seen, &mut strings);
                    }
                    InstructionKind::IndexLoad { object, index, .. } => {
                        push_operand_string(object, &mut seen, &mut strings);
                        push_operand_string(index, &mut seen, &mut strings);
                    }
                    InstructionKind::IndexStore { index, value, .. } => {
                        push_operand_string(index, &mut seen, &mut strings);
                        push_operand_string(value, &mut seen, &mut strings);
                    }
                    InstructionKind::Move { .. }
                    | InstructionKind::Convert { .. }
                    | InstructionKind::Drop { .. }
                    | InstructionKind::Borrow { .. }
                    | InstructionKind::BorrowMut { .. }
                    | InstructionKind::EndBorrow { .. }
                    | InstructionKind::IterNext { .. }
                    | InstructionKind::IterWriteBack { .. }
                    | InstructionKind::StructAlloc { .. }
                    | InstructionKind::EnumAlloc { .. }
                    | InstructionKind::EnumUnpack { .. }
                    | InstructionKind::ArrayAlloc { .. } => {}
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

#[cfg(test)]
mod tests {
    use super::{
        JsonResultShell, descriptor_bytes, is_heap_type, is_valid_foreign_symbol,
        resolve_env_args_shell, resolve_env_at_shell, resolve_env_get_shell,
        resolve_foreign_result_shell, resolve_fs_read_text_shell, resolve_fs_write_shell,
        resolve_json_as_bool_shell, resolve_json_as_int_shell, resolve_json_as_string_shell,
        resolve_json_at_shell, resolve_json_error_shell, resolve_json_field_shell,
        resolve_json_parse_shell, resolve_process_close_stdin_shell, resolve_process_finish_shell,
        resolve_process_result_shell, resolve_process_run_shell, resolve_process_spawn_shell,
        resolve_process_status_shell, type_contains_child,
    };
    use crate::CodegenError;
    use yom_mir::{MirEnum, MirEnumField, MirField, MirModule, MirStruct, MirVariant};
    use yom_resolve::SymbolId;
    use yom_types::{ArrayElement, Layout, Primitive, Type};

    fn read_u32(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("u32 bytes"))
    }

    fn read_u16(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("u16 bytes"))
    }

    fn descriptor_module() -> MirModule {
        let tiny = SymbolId::from_index(0);
        let mixed = SymbolId::from_index(1);
        let wide = SymbolId::from_index(2);
        MirModule {
            enums: Vec::new(),
            structs: vec![
                MirStruct {
                    symbol: tiny,
                    name: "Tiny".to_owned(),
                    fields: vec![MirField {
                        name: "x".to_owned(),
                        ty: Type::primitive(Primitive::U8),
                        offset: 0,
                    }],
                    copyable: true,
                    layout: Layout { size: 1, align: 1 },
                    destruction_hook: None,
                    collection: None,
                },
                MirStruct {
                    symbol: mixed,
                    name: "Mixed".to_owned(),
                    fields: vec![
                        MirField {
                            name: "a".to_owned(),
                            ty: Type::primitive(Primitive::U8),
                            offset: 0,
                        },
                        MirField {
                            name: "child".to_owned(),
                            ty: Type::Struct(tiny),
                            offset: 8,
                        },
                        MirField {
                            name: "tail".to_owned(),
                            ty: Type::primitive(Primitive::U8),
                            offset: 16,
                        },
                    ],
                    copyable: true,
                    layout: Layout { size: 24, align: 8 },
                    destruction_hook: None,
                    collection: None,
                },
                MirStruct {
                    symbol: wide,
                    name: "Wide".to_owned(),
                    fields: vec![
                        MirField {
                            name: "a".to_owned(),
                            ty: Type::int(),
                            offset: 0,
                        },
                        MirField {
                            name: "b".to_owned(),
                            ty: Type::int(),
                            offset: 8,
                        },
                        MirField {
                            name: "c".to_owned(),
                            ty: Type::int(),
                            offset: 16,
                        },
                    ],
                    copyable: true,
                    layout: Layout { size: 24, align: 8 },
                    destruction_hook: None,
                    collection: None,
                },
            ],
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    #[test]
    fn descriptors_encode_physical_field_offsets_and_array_strides() {
        let module = descriptor_module();
        let mixed = descriptor_bytes(&module, Type::Struct(SymbolId::from_index(1)))
            .expect("mixed descriptor")
            .expect("heap struct descriptor");
        assert_eq!(read_u32(&mixed, 0), 24);
        assert_eq!(read_u16(&mixed, 4), 8);
        assert_eq!(mixed[6], 3);
        assert_eq!(read_u32(&mixed, 8), 1);
        assert_eq!(read_u32(&mixed, 16), 8);

        let tiny_array = descriptor_bytes(
            &module,
            Type::Array {
                element: ArrayElement::Struct(SymbolId::from_index(0)),
                length: 3,
            },
        )
        .expect("tiny array descriptor")
        .expect("array descriptor");
        assert_eq!(read_u32(&tiny_array, 0), 24);
        assert_eq!(read_u16(&tiny_array, 4), 8);
        assert_eq!(tiny_array[6], 4);
        assert_eq!(read_u32(&tiny_array, 8), 8);
        assert_eq!(read_u32(&tiny_array, 12), 3);
        assert_ne!(read_u32(&tiny_array, 16), 0);

        let byte_array = descriptor_bytes(
            &module,
            Type::Array {
                element: ArrayElement::Primitive(Primitive::U8),
                length: 3,
            },
        )
        .expect("byte array descriptor")
        .expect("array descriptor");
        assert_eq!(read_u32(&byte_array, 0), 3);
        assert_eq!(read_u16(&byte_array, 4), 1);
        assert_eq!(read_u32(&byte_array, 8), 1);
        assert_eq!(read_u32(&byte_array, 12), 3);
        assert_eq!(read_u32(&byte_array, 16), 0);

        let wide_array = descriptor_bytes(
            &module,
            Type::Array {
                element: ArrayElement::Struct(SymbolId::from_index(2)),
                length: 2,
            },
        )
        .expect("wide array descriptor")
        .expect("array descriptor");
        assert_eq!(read_u32(&wide_array, 0), 16);
        assert_eq!(read_u16(&wide_array, 4), 8);
        assert_eq!(read_u32(&wide_array, 8), 8);
        assert_eq!(read_u32(&wide_array, 12), 2);
        assert_ne!(read_u32(&wide_array, 16), 0);
    }

    #[test]
    fn enum_descriptors_encode_kind5_variants_in_reverse_child_order() {
        let mixed = SymbolId::from_index(7);
        let module = MirModule {
            structs: Vec::new(),
            enums: vec![MirEnum {
                symbol: mixed,
                name: "Mixed".to_owned(),
                variants: vec![
                    MirVariant {
                        name: "Num".to_owned(),
                        discriminant: 10,
                        payload: vec![],
                    },
                    MirVariant {
                        name: "Pair".to_owned(),
                        discriminant: 7,
                        payload: vec![
                            MirEnumField {
                                ty: Type::primitive(Primitive::String),
                                offset: 8,
                            },
                            MirEnumField {
                                ty: Type::primitive(Primitive::Buffer),
                                offset: 16,
                            },
                            MirEnumField {
                                ty: Type::primitive(Primitive::U8),
                                offset: 24,
                            },
                        ],
                    },
                ],
                copyable: false,
                payload_offset: 8,
                layout: Layout { size: 32, align: 8 },
            }],
            functions: Vec::new(),
            tests: Vec::new(),
        };
        let bytes = descriptor_bytes(&module, Type::Enum(mixed))
            .expect("mixed descriptor")
            .expect("heap enum descriptor");
        // Header: size 32, align 8, kind 5, a = 2 variants, b = 0.
        assert_eq!(read_u32(&bytes, 0), 32);
        assert_eq!(read_u16(&bytes, 4), 8);
        assert_eq!(bytes[6], 5);
        assert_eq!(read_u32(&bytes, 8), 2);
        assert_eq!(read_u32(&bytes, 12), 0);
        // Variant 0 (unit, discriminant 10): no children.
        assert_eq!(read_u32(&bytes, 16), 10);
        assert_eq!(read_u32(&bytes, 20), 0);
        // Variant 1 (discriminant 7): two heap children in reverse
        // payload order (buffer @16 first, then string @8); the scalar
        // u8 field has no child record.
        assert_eq!(read_u32(&bytes, 24), 7);
        assert_eq!(read_u32(&bytes, 28), 2);
        assert_eq!(read_u32(&bytes, 32), 16);
        assert_eq!(read_u32(&bytes, 36), 16);
        assert_eq!(bytes[32 + 8 + 6], 2, "first child is the buffer descriptor");
        assert_eq!(read_u32(&bytes, 56), 8);
        assert_eq!(read_u32(&bytes, 60), 16);
        assert_eq!(
            bytes[56 + 8 + 6],
            1,
            "second child is the string descriptor"
        );
        assert_eq!(bytes.len(), 80);
    }

    #[test]
    fn sealed_owner_descriptors_are_leaves_6_7_8_and_9() {
        let module = MirModule {
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        };
        for (ty, kind) in [
            (Type::Arguments, 6u8),
            (Type::ProcessOutput, 7u8),
            (Type::JsonValue, 8u8),
            // ADR-031: `Child` is the drop-only leaf 9 (the
            // runtime routes its drop to `yom_child_drop`;
            // codegen rejects every clone before the generic
            // clone helper, and there is no clone symbol).
            (Type::Child, 9u8),
        ] {
            assert!(is_heap_type(ty), "{ty}");
            let bytes = descriptor_bytes(&module, ty)
                .expect("sealed descriptor")
                .expect("sealed leaf descriptor");
            // Leaf header like string/buffer: zero size/alignment,
            // kind at byte 6, zero a/b words, no child records.
            assert_eq!(bytes.len(), 16, "{ty}");
            assert_eq!(read_u32(&bytes, 0), 0, "{ty}");
            assert_eq!(read_u16(&bytes, 4), 0, "{ty}");
            assert_eq!(bytes[6], kind, "{ty}");
            assert_eq!(bytes[7], 0, "{ty}");
            assert_eq!(read_u32(&bytes, 8), 0, "{ty}");
            assert_eq!(read_u32(&bytes, 12), 0, "{ty}");
        }
    }

    #[test]
    fn enum_descriptors_nest_sealed_owner_result_payloads() {
        for (payload_ty, kind) in [
            (Type::Arguments, 6u8),
            (Type::ProcessOutput, 7u8),
            (Type::JsonValue, 8u8),
            // ADR-031: a `Child` payload (the `spawn` result)
            // nests leaf 9 so dropping the aggregate still runs
            // the child destructor, while cloning the aggregate
            // is rejected in `emit_clone`.
            (Type::Child, 9u8),
        ] {
            let result = SymbolId::from_index(3);
            let module = MirModule {
                structs: Vec::new(),
                enums: vec![MirEnum {
                    symbol: result,
                    name: "Result".to_owned(),
                    variants: vec![
                        MirVariant {
                            name: "Ok".to_owned(),
                            discriminant: 0,
                            payload: vec![MirEnumField {
                                ty: payload_ty,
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
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                }],
                functions: Vec::new(),
                tests: Vec::new(),
            };
            let bytes = descriptor_bytes(&module, Type::Enum(result))
                .expect("result descriptor")
                .expect("heap enum descriptor");
            assert_eq!(bytes[6], 5, "{payload_ty}");
            // Active `Ok` variant at byte 16: discriminant 0, one
            // heap child at offset 8 whose descriptor is the sealed
            // leaf (16 bytes, kind 6, 7, 8 or 9).
            assert_eq!(read_u32(&bytes, 16), 0, "{payload_ty}");
            assert_eq!(read_u32(&bytes, 20), 1, "{payload_ty}");
            assert_eq!(read_u32(&bytes, 24), 8, "{payload_ty}");
            assert_eq!(read_u32(&bytes, 28), 16, "{payload_ty}");
            assert_eq!(bytes[24 + 8 + 6], kind, "{payload_ty}");
            // ADR-031: the nested `Child` leaf is recognized by
            // the clone gate no matter how it was reached.
            assert_eq!(
                type_contains_child(&module, Type::Enum(result)),
                payload_ty == Type::Child,
                "{payload_ty}"
            );
            // `Err` variant follows with no heap children.
            assert_eq!(read_u32(&bytes, 48), 1, "{payload_ty}");
            assert_eq!(read_u32(&bytes, 52), 0, "{payload_ty}");
            assert_eq!(bytes.len(), 56, "{payload_ty}");
        }
    }

    fn env_error_enum(symbol: SymbolId) -> MirEnum {
        MirEnum {
            symbol,
            name: "EnvError".to_owned(),
            variants: [("InvalidName", 0), ("InvalidText", 1), ("Io", 2)]
                .iter()
                .map(|(name, discriminant)| MirVariant {
                    name: (*name).to_owned(),
                    discriminant: *discriminant,
                    payload: Vec::new(),
                })
                .collect(),
            copyable: true,
            payload_offset: 8,
            layout: Layout { size: 8, align: 4 },
        }
    }

    fn args_result_module(
        ok_ty: Type,
        err_ty: Type,
        env_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(40);
        let env = SymbolId::from_index(41);
        let module = MirModule {
            structs: Vec::new(),
            enums: vec![
                MirEnum {
                    symbol: result,
                    name: "Result".to_owned(),
                    variants: vec![
                        MirVariant {
                            name: "Ok".to_owned(),
                            discriminant: 0,
                            payload: vec![MirEnumField {
                                ty: ok_ty,
                                offset: 8,
                            }],
                        },
                        MirVariant {
                            name: "Err".to_owned(),
                            discriminant: 1,
                            payload: vec![MirEnumField {
                                ty: err_ty,
                                offset: 8,
                            }],
                        },
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                env_error.unwrap_or_else(|| env_error_enum(env)),
            ],
            functions: Vec::new(),
            tests: Vec::new(),
        };
        (module, Type::Enum(result))
    }

    #[test]
    fn env_args_shell_reads_ok_err_and_invalid_text_from_metadata() {
        // Positive (ADR-029): Ok 0 carries `Arguments` @8, Err 1
        // carries the `EnvError` shell @8, and the startup failure
        // is `InvalidText` with discriminant 1 inside it.
        let env = SymbolId::from_index(41);
        let (module, dest_ty) = args_result_module(Type::Arguments, Type::Enum(env), None);
        let shell = resolve_env_args_shell(&module, dest_ty).expect("args shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.env_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
        assert_eq!(shell.invalid_text_discriminant, 1);
    }

    #[test]
    fn env_args_shell_rejects_forged_result_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that is
        // not `Arguments` (the `ProcessOutput` swap included), a
        // non-enum `Err` payload, and an error enum without a unit
        // `InvalidText` variant all fail before emission.
        let env = SymbolId::from_index(41);
        let (module, _) = args_result_module(Type::Arguments, Type::Enum(env), None);
        for bad_dest in [Type::Arguments, Type::int()] {
            let error = resolve_env_args_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_ty in [Type::ProcessOutput, Type::int()] {
            let (module, dest_ty) = args_result_module(ok_ty, Type::Enum(env), None);
            let error = resolve_env_args_shell(&module, dest_ty)
                .expect_err("wrong Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Ok` payload"), "{error}");
        }
        let (module, dest_ty) = args_result_module(Type::Arguments, Type::int(), None);
        let error = resolve_env_args_shell(&module, dest_ty)
            .expect_err("non-enum Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut missing_text = env_error_enum(env);
        missing_text
            .variants
            .retain(|variant| variant.name != "InvalidText");
        let (module, dest_ty) =
            args_result_module(Type::Arguments, Type::Enum(env), Some(missing_text));
        let error = resolve_env_args_shell(&module, dest_ty)
            .expect_err("missing InvalidText must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("InvalidText"), "{error}");

        let mut payload_text = env_error_enum(env);
        payload_text.variants[1].payload = vec![MirEnumField {
            ty: Type::int(),
            offset: 8,
        }];
        let (module, dest_ty) =
            args_result_module(Type::Arguments, Type::Enum(env), Some(payload_text));
        let error = resolve_env_args_shell(&module, dest_ty)
            .expect_err("payload-carrying InvalidText must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    }

    fn at_option_module(none_payload: Vec<MirEnumField>, some_ty: Type) -> (MirModule, Type) {
        let option = SymbolId::from_index(42);
        let module = MirModule {
            structs: Vec::new(),
            enums: vec![MirEnum {
                symbol: option,
                name: "Option".to_owned(),
                variants: vec![
                    MirVariant {
                        name: "None".to_owned(),
                        discriminant: 0,
                        payload: none_payload,
                    },
                    MirVariant {
                        name: "Some".to_owned(),
                        discriminant: 1,
                        payload: vec![MirEnumField {
                            ty: some_ty,
                            offset: 8,
                        }],
                    },
                ],
                copyable: false,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
            }],
            functions: Vec::new(),
            tests: Vec::new(),
        };
        (module, Type::Enum(option))
    }

    #[test]
    fn env_at_shell_reads_none_and_some_string_from_metadata() {
        // Positive (ADR-029): None 0 is unit, Some 1 carries the
        // owned `string` handle at offset 8.
        let (module, dest_ty) = at_option_module(Vec::new(), Type::primitive(Primitive::String));
        let shell = resolve_env_at_shell(&module, dest_ty).expect("at shell resolves");
        assert_eq!(shell.option_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.none_discriminant, 0);
        assert_eq!(shell.some_discriminant, 1);
        assert_eq!(shell.some_offset, 8);
    }

    #[test]
    fn env_at_shell_rejects_forged_option_shapes() {
        // Negative: a non-enum destination, a payload-carrying
        // `None`, and a `Some` payload that is not `string` (the
        // `Arguments` swap included) all fail before emission.
        let (module, _) = at_option_module(Vec::new(), Type::primitive(Primitive::String));
        for bad_dest in [Type::Arguments, Type::int()] {
            let error = resolve_env_at_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) = at_option_module(
            vec![MirEnumField {
                ty: Type::int(),
                offset: 8,
            }],
            Type::primitive(Primitive::String),
        );
        let error = resolve_env_at_shell(&module, dest_ty)
            .expect_err("payload-carrying None must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        for some_ty in [Type::Arguments, Type::int()] {
            let (module, dest_ty) = at_option_module(Vec::new(), some_ty);
            let error = resolve_env_at_shell(&module, dest_ty)
                .expect_err("wrong Some payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Some` payload"), "{error}");
        }
    }

    fn foreign_result_module(
        ok_ty: Type,
        err_ty: Type,
        ok_discriminant: u32,
        err_discriminant: u32,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(43);
        let module = MirModule {
            structs: Vec::new(),
            enums: vec![MirEnum {
                symbol: result,
                name: "Result[int, int]".to_owned(),
                variants: vec![
                    MirVariant {
                        name: "Ok".to_owned(),
                        discriminant: ok_discriminant,
                        payload: vec![MirEnumField {
                            ty: ok_ty,
                            offset: 8,
                        }],
                    },
                    MirVariant {
                        name: "Err".to_owned(),
                        discriminant: err_discriminant,
                        payload: vec![MirEnumField {
                            ty: err_ty,
                            offset: 8,
                        }],
                    },
                ],
                copyable: true,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
            }],
            functions: Vec::new(),
            tests: Vec::new(),
        };
        (module, Type::Enum(result))
    }

    #[test]
    fn foreign_result_shell_reads_canonical_int_result() {
        let (module, dest_ty) = foreign_result_module(Type::int(), Type::int(), 0, 1);
        let signature = yom_mir::ForeignSignature::LegacyCount;
        let shell = resolve_foreign_result_shell(&module, dest_ty, signature).unwrap();
        assert_eq!(shell.layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
    }

    #[test]
    fn foreign_owned_shell_must_match_the_granted_owner() {
        let text = Primitive::String;
        let (mut module, dest) = foreign_result_module(Type::primitive(text), Type::int(), 0, 1);
        let signature = yom_mir::ForeignSignature::owned(&[text], text, 4).unwrap();
        assert!(resolve_foreign_result_shell(&module, dest, signature).is_err());
        module.enums[0].copyable = false;
        assert!(resolve_foreign_result_shell(&module, dest, signature).is_ok());
        let binary = yom_mir::ForeignSignature::owned(&[text], Primitive::Buffer, 4).unwrap();
        assert!(resolve_foreign_result_shell(&module, dest, binary).is_err());
    }

    #[test]
    fn foreign_result_shell_rejects_forged_shapes() {
        let signature = yom_mir::ForeignSignature::LegacyCount;
        // Negative: non-enum destination, wrong payload types,
        // swapped discriminants, and a non-copyable shell are all
        // rejected before emission.
        let (module, _) = foreign_result_module(Type::int(), Type::int(), 0, 1);
        for bad_dest in [Type::int(), Type::primitive(Primitive::String)] {
            let error = resolve_foreign_result_shell(&module, bad_dest, signature)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for (ok_ty, err_ty) in [
            (Type::primitive(Primitive::String), Type::int()),
            (Type::int(), Type::primitive(Primitive::String)),
        ] {
            let (module, dest_ty) = foreign_result_module(ok_ty, err_ty, 0, 1);
            let error = resolve_foreign_result_shell(&module, dest_ty, signature)
                .expect_err("wrong payload type must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) = foreign_result_module(Type::int(), Type::int(), 1, 0);
        let error = resolve_foreign_result_shell(&module, dest_ty, signature)
            .expect_err("swapped discriminants must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");

        let (mut module, dest_ty) = foreign_result_module(Type::int(), Type::int(), 0, 1);
        module.enums[0].copyable = false;
        let error = resolve_foreign_result_shell(&module, dest_ty, signature)
            .expect_err("non-copyable shell must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    }

    #[test]
    fn foreign_symbol_validation_matches_the_v1_profile_pattern() {
        for valid in [
            "yom_bytecount_v1_count",
            "yom_wordcount_v1_count",
            "yom_a_v1_count",
            "yom_a1_b2_v1_count",
        ] {
            assert!(is_valid_foreign_symbol(valid), "{valid} must be valid");
        }
        for invalid in [
            "yom_bytecount_v2_count",
            "yom_Bytecount_v1_count",
            "yom_bytecount_v1_count;",
            "yom__v1_count",
            "yom_1count_v1_count",
            "bytecount_v1_count",
            "",
        ] {
            assert!(
                !is_valid_foreign_symbol(invalid),
                "{invalid} must be invalid"
            );
        }
    }

    fn payload_field(ty: Type) -> MirEnumField {
        MirEnumField { ty, offset: 8 }
    }

    fn unit_variant(name: &str, discriminant: u32) -> MirVariant {
        MirVariant {
            name: name.to_owned(),
            discriminant,
            payload: Vec::new(),
        }
    }

    fn payload_variant(name: &str, discriminant: u32, ty: Type) -> MirVariant {
        MirVariant {
            name: name.to_owned(),
            discriminant,
            payload: vec![payload_field(ty)],
        }
    }

    fn enum_shell(
        symbol: SymbolId,
        name: &str,
        variants: Vec<MirVariant>,
        copyable: bool,
        layout: Layout,
    ) -> MirEnum {
        MirEnum {
            symbol,
            name: name.to_owned(),
            variants,
            copyable,
            payload_offset: 8,
            layout,
        }
    }

    fn file_error_enum(symbol: SymbolId) -> MirEnum {
        enum_shell(
            symbol,
            "FileError",
            [
                ("InvalidPath", 0),
                ("NotFound", 1),
                ("PermissionDenied", 2),
                ("InvalidText", 3),
                ("TooLarge", 4),
                ("Io", 5),
            ]
            .iter()
            .map(|(name, discriminant)| unit_variant(name, *discriminant))
            .collect(),
            true,
            Layout { size: 8, align: 4 },
        )
    }

    fn json_error_enum(symbol: SymbolId) -> MirEnum {
        // Canonical ADR-030 shell: tags 0-5 each carry one `int`
        // payload at offset 8, tags 6-8 are unit, layout 16/8.
        let mut variants: Vec<MirVariant> = [
            "InvalidSyntax",
            "TrailingData",
            "DuplicateKey",
            "InvalidUnicode",
            "LimitExceeded",
            "InvalidText",
        ]
        .iter()
        .enumerate()
        .map(|(tag, name)| payload_variant(name, u32::try_from(tag).expect("tag"), Type::int()))
        .collect();
        variants.extend(
            [("WrongKind", 6), ("NotInteger", 7), ("OutOfRange", 8)]
                .iter()
                .map(|(name, discriminant)| unit_variant(name, *discriminant)),
        );
        enum_shell(
            symbol,
            "JsonError",
            variants,
            true,
            Layout { size: 16, align: 8 },
        )
    }

    fn json_result_module(
        ok_payload: Vec<MirEnumField>,
        err_ty: Type,
        json_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(70);
        let json = SymbolId::from_index(71);
        let module = module_with_enums(vec![
            result_enum_with(result, ok_payload, err_ty),
            json_error.unwrap_or_else(|| json_error_enum(json)),
        ]);
        (module, Type::Enum(result))
    }

    fn json_option_result_module(
        ok_ty: Type,
        err_ty: Type,
        option: Option<MirEnum>,
        json_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(72);
        let option_symbol = SymbolId::from_index(73);
        let json = SymbolId::from_index(71);
        let module = module_with_enums(vec![
            result_enum_with(result, vec![payload_field(ok_ty)], err_ty),
            option.unwrap_or_else(|| option_enum_with(option_symbol, Vec::new(), Type::JsonValue)),
            json_error.unwrap_or_else(|| json_error_enum(json)),
        ]);
        (module, Type::Enum(result))
    }

    fn option_enum_with(
        symbol: SymbolId,
        none_payload: Vec<MirEnumField>,
        some_ty: Type,
    ) -> MirEnum {
        enum_shell(
            symbol,
            "Option",
            vec![
                MirVariant {
                    name: "None".to_owned(),
                    discriminant: 0,
                    payload: none_payload,
                },
                payload_variant("Some", 1, some_ty),
            ],
            false,
            Layout { size: 16, align: 8 },
        )
    }

    fn result_enum_with(symbol: SymbolId, ok_payload: Vec<MirEnumField>, err_ty: Type) -> MirEnum {
        enum_shell(
            symbol,
            "Result",
            vec![
                MirVariant {
                    name: "Ok".to_owned(),
                    discriminant: 0,
                    payload: ok_payload,
                },
                payload_variant("Err", 1, err_ty),
            ],
            false,
            Layout { size: 16, align: 8 },
        )
    }

    fn module_with_enums(enums: Vec<MirEnum>) -> MirModule {
        MirModule {
            structs: Vec::new(),
            enums,
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    fn get_result_module(
        ok_ty: Type,
        err_ty: Type,
        option: Option<MirEnum>,
        env_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(50);
        let option_symbol = SymbolId::from_index(51);
        let env = SymbolId::from_index(52);
        let module = module_with_enums(vec![
            result_enum_with(result, vec![payload_field(ok_ty)], err_ty),
            option.unwrap_or_else(|| {
                option_enum_with(
                    option_symbol,
                    Vec::new(),
                    Type::primitive(Primitive::String),
                )
            }),
            env_error.unwrap_or_else(|| env_error_enum(env)),
        ]);
        (module, Type::Enum(result))
    }

    #[test]
    fn env_get_shell_reads_nested_option_result_from_metadata() {
        // Positive (ADR-029, P5.13): Ok 0 carries the nested
        // `Option[string]` shell @8 (None 0 unit, Some 1 string
        // @8), Err 1 carries `EnvError` @8, and every `EnvError`
        // discriminant equals its runtime tag.
        let option = SymbolId::from_index(51);
        let env = SymbolId::from_index(52);
        let (module, dest_ty) = get_result_module(Type::Enum(option), Type::Enum(env), None, None);
        let shell = resolve_env_get_shell(&module, dest_ty).expect("get shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.option_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.env_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
        assert_eq!(shell.none_discriminant, 0);
        assert_eq!(shell.some_discriminant, 1);
        assert_eq!(shell.some_offset, 8);
    }

    #[test]
    fn env_get_shell_rejects_forged_nested_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that is
        // not the nested `Option` enum, a payload-carrying `None`,
        // a `Some` payload that is not `string`, a non-enum `Err`
        // payload, and an `EnvError` that is missing a variant,
        // carries a payload variant, or re-tags a variant away
        // from its runtime tag all fail before emission.
        let option = SymbolId::from_index(51);
        let env = SymbolId::from_index(52);
        let (module, _) = get_result_module(Type::Enum(option), Type::Enum(env), None, None);
        for bad_dest in [Type::Arguments, Type::int()] {
            let error = resolve_env_get_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) = get_result_module(
            Type::primitive(Primitive::String),
            Type::Enum(env),
            None,
            None,
        );
        let error =
            resolve_env_get_shell(&module, dest_ty).expect_err("non-enum Ok payload rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Ok` payload"), "{error}");

        let bad_option = option_enum_with(option, Vec::new(), Type::Arguments);
        let (module, dest_ty) =
            get_result_module(Type::Enum(option), Type::Enum(env), Some(bad_option), None);
        let error = resolve_env_get_shell(&module, dest_ty)
            .expect_err("wrong Some payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Some` payload"), "{error}");

        let bad_option = option_enum_with(
            option,
            vec![payload_field(Type::int())],
            Type::primitive(Primitive::String),
        );
        let (module, dest_ty) =
            get_result_module(Type::Enum(option), Type::Enum(env), Some(bad_option), None);
        let error = resolve_env_get_shell(&module, dest_ty)
            .expect_err("payload-carrying None must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("unit"), "{error}");

        let (module, dest_ty) = get_result_module(Type::Enum(option), Type::int(), None, None);
        let error =
            resolve_env_get_shell(&module, dest_ty).expect_err("non-enum Err payload rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut missing_io = env_error_enum(env);
        missing_io.variants.retain(|variant| variant.name != "Io");
        let (module, dest_ty) =
            get_result_module(Type::Enum(option), Type::Enum(env), None, Some(missing_io));
        let error =
            resolve_env_get_shell(&module, dest_ty).expect_err("missing Io must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("Io"), "{error}");

        let mut retagged = env_error_enum(env);
        retagged.variants[2].discriminant = 9;
        let (module, dest_ty) =
            get_result_module(Type::Enum(option), Type::Enum(env), None, Some(retagged));
        let error =
            resolve_env_get_shell(&module, dest_ty).expect_err("re-tagged Io must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let mut payload_text = env_error_enum(env);
        payload_text.variants[1].payload = vec![payload_field(Type::int())];
        let (module, dest_ty) = get_result_module(
            Type::Enum(option),
            Type::Enum(env),
            None,
            Some(payload_text),
        );
        let error = resolve_env_get_shell(&module, dest_ty)
            .expect_err("payload-carrying InvalidText must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("unit"), "{error}");
    }

    fn fs_result_module(
        ok_payload: Vec<MirEnumField>,
        err_ty: Type,
        file_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(60);
        let file = SymbolId::from_index(61);
        let module = module_with_enums(vec![
            result_enum_with(result, ok_payload, err_ty),
            file_error.unwrap_or_else(|| file_error_enum(file)),
        ]);
        (module, Type::Enum(result))
    }

    #[test]
    fn fs_read_text_shell_reads_string_result_from_metadata() {
        // Positive (ADR-029, P5.11): Ok 0 carries the owned
        // `string` @8, Err 1 carries `FileError` @8, and every
        // `FileError` discriminant equals its runtime tag.
        let file = SymbolId::from_index(61);
        let (module, dest_ty) = fs_result_module(
            vec![payload_field(Type::primitive(Primitive::String))],
            Type::Enum(file),
            None,
        );
        let shell = resolve_fs_read_text_shell(&module, dest_ty).expect("read shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.file_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
    }

    #[test]
    fn fs_read_text_shell_rejects_forged_result_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that
        // is not `string` (the unit-`Ok` and `Arguments` swaps
        // included), a non-enum `Err` payload, and a `FileError`
        // that is missing a variant, carries a payload variant,
        // or re-tags a variant away from its runtime tag all fail
        // before emission.
        let file = SymbolId::from_index(61);
        let string = vec![payload_field(Type::primitive(Primitive::String))];
        let (module, _) = fs_result_module(string.clone(), Type::Enum(file), None);
        for bad_dest in [Type::Arguments, Type::int()] {
            let error = resolve_fs_read_text_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_payload in [
            Vec::new(),
            vec![payload_field(Type::Arguments)],
            vec![payload_field(Type::int())],
        ] {
            let (module, dest_ty) = fs_result_module(ok_payload, Type::Enum(file), None);
            let error = resolve_fs_read_text_shell(&module, dest_ty)
                .expect_err("wrong Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) = fs_result_module(string.clone(), Type::int(), None);
        let error = resolve_fs_read_text_shell(&module, dest_ty)
            .expect_err("non-enum Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut missing_large = file_error_enum(file);
        missing_large
            .variants
            .retain(|variant| variant.name != "TooLarge");
        let (module, dest_ty) =
            fs_result_module(string.clone(), Type::Enum(file), Some(missing_large));
        let error = resolve_fs_read_text_shell(&module, dest_ty)
            .expect_err("missing TooLarge must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("TooLarge"), "{error}");

        let mut retagged = file_error_enum(file);
        retagged.variants[1].discriminant = 9;
        let (module, dest_ty) = fs_result_module(string.clone(), Type::Enum(file), Some(retagged));
        let error = resolve_fs_read_text_shell(&module, dest_ty)
            .expect_err("re-tagged NotFound must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let mut payload_io = file_error_enum(file);
        payload_io.variants[5].payload = vec![payload_field(Type::int())];
        let (module, dest_ty) = fs_result_module(string, Type::Enum(file), Some(payload_io));
        let error = resolve_fs_read_text_shell(&module, dest_ty)
            .expect_err("payload-carrying Io must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("unit"), "{error}");
    }

    #[test]
    fn fs_write_text_shell_reads_unit_ok_result_from_metadata() {
        // Positive (ADR-029, P5.11): Ok 0 is the unit success
        // variant with no payload field, Err 1 carries
        // `FileError` @8, and every `FileError` discriminant
        // equals its runtime tag.
        let file = SymbolId::from_index(61);
        let (module, dest_ty) = fs_result_module(Vec::new(), Type::Enum(file), None);
        let shell = resolve_fs_write_shell(&module, dest_ty).expect("write shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.file_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
    }

    #[test]
    fn fs_write_text_shell_rejects_forged_result_shapes() {
        // Negative: a non-enum destination, a payload-carrying
        // `Ok` (a `void`-typed or `string` field included: the
        // canonical success contributes no field at all), a
        // non-enum `Err` payload, and a `FileError` that is
        // missing a variant or re-tags a variant away from its
        // runtime tag all fail before emission.
        let file = SymbolId::from_index(61);
        let (module, _) = fs_result_module(Vec::new(), Type::Enum(file), None);
        for bad_dest in [Type::Arguments, Type::int()] {
            let error = resolve_fs_write_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_ty in [Type::void(), Type::primitive(Primitive::String)] {
            let (module, dest_ty) =
                fs_result_module(vec![payload_field(ok_ty)], Type::Enum(file), None);
            let error = resolve_fs_write_shell(&module, dest_ty)
                .expect_err("payload-carrying Ok must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("unit"), "{error}");
        }
        let (module, dest_ty) = fs_result_module(Vec::new(), Type::int(), None);
        let error = resolve_fs_write_shell(&module, dest_ty)
            .expect_err("non-enum Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut missing_io = file_error_enum(file);
        missing_io.variants.retain(|variant| variant.name != "Io");
        let (module, dest_ty) = fs_result_module(Vec::new(), Type::Enum(file), Some(missing_io));
        let error =
            resolve_fs_write_shell(&module, dest_ty).expect_err("missing Io must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("Io"), "{error}");

        let mut retagged = file_error_enum(file);
        retagged.variants[0].discriminant = 9;
        let (module, dest_ty) = fs_result_module(Vec::new(), Type::Enum(file), Some(retagged));
        let error = resolve_fs_write_shell(&module, dest_ty)
            .expect_err("re-tagged InvalidPath must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");
    }

    #[test]
    fn json_error_shell_reads_canonical_tags_payloads_and_layout() {
        // Positive (ADR-030): tags 0-5 carry one `int` payload at
        // the checked offset 8, tags 6-8 are unit, discriminants
        // are exactly 0-8 and the layout is size 16, align 8.
        let json = SymbolId::from_index(71);
        let module = module_with_enums(vec![json_error_enum(json)]);
        let shell = resolve_json_error_shell(&module, Type::Enum(json), "`__json_parse`")
            .expect("json error shell resolves");
        assert_eq!(shell.layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.detail_offset, 8);
        assert_eq!(shell.wrong_kind_discriminant, 6);
    }

    #[test]
    fn json_error_shell_rejects_forged_variant_shapes_and_layouts() {
        // Negative: a missing variant, an extra variant, a
        // re-tagged variant, a unit payload variant, a
        // payload-carrying unit variant, a wrong payload type, a
        // wrong payload offset, a wrong payload_offset and a
        // wrong size/alignment layout all fail before emission.
        let json = SymbolId::from_index(71);
        let resolve = |enumeration: MirEnum| {
            let module = module_with_enums(vec![enumeration]);
            resolve_json_error_shell(&module, Type::Enum(json), "`__json_parse`")
        };

        let mut missing = json_error_enum(json);
        missing
            .variants
            .retain(|variant| variant.name != "NotInteger");
        let error = resolve(missing).expect_err("missing NotInteger must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");

        let mut extra = json_error_enum(json);
        extra.variants.push(unit_variant("Extra", 9));
        let error = resolve(extra).expect_err("extra variant must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");

        let mut retagged = json_error_enum(json);
        retagged.variants[8].discriminant = 2;
        let error = resolve(retagged).expect_err("re-tagged OutOfRange must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let mut unit_payload = json_error_enum(json);
        unit_payload.variants[0].payload = Vec::new();
        let error = resolve(unit_payload).expect_err("unit InvalidSyntax must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");

        let mut payload_unit = json_error_enum(json);
        payload_unit.variants[6].payload = vec![payload_field(Type::int())];
        let error = resolve(payload_unit).expect_err("payload WrongKind must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("unit"), "{error}");

        let mut wrong_payload_ty = json_error_enum(json);
        wrong_payload_ty.variants[2].payload[0].ty = Type::primitive(Primitive::String);
        let error = resolve(wrong_payload_ty).expect_err("string detail payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`int`"), "{error}");

        let mut wrong_offset = json_error_enum(json);
        wrong_offset.variants[3].payload[0].offset = 16;
        let error = resolve(wrong_offset).expect_err("wrong payload offset must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("offset"), "{error}");

        let mut wrong_payload_offset = json_error_enum(json);
        wrong_payload_offset.payload_offset = 4;
        let error =
            resolve(wrong_payload_offset).expect_err("wrong payload_offset must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("offset"), "{error}");

        for layout in [
            Layout { size: 8, align: 4 },
            Layout { size: 24, align: 8 },
            Layout { size: 16, align: 4 },
        ] {
            let mut wrong_layout = json_error_enum(json);
            wrong_layout.layout = layout;
            let error = resolve(wrong_layout).expect_err("wrong layout must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("layout"), "{error}");
        }

        let module = module_with_enums(vec![json_error_enum(json)]);
        let error = resolve_json_error_shell(&module, Type::int(), "`__json_parse`")
            .expect_err("non-enum error payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    }

    #[test]
    fn json_parse_shell_reads_json_value_result_from_metadata() {
        // Positive (ADR-030): Ok 0 carries `JsonValue` @8, Err 1
        // carries `JsonError` @8, the detail payload offset is
        // the checked offset 8 and `WrongKind` is tag 6.
        let json = SymbolId::from_index(71);
        let (module, dest_ty) =
            json_result_module(vec![payload_field(Type::JsonValue)], Type::Enum(json), None);
        let shell = resolve_json_parse_shell(&module, dest_ty).expect("parse shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.json_error_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.ok_payload_ty, Type::JsonValue);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
        assert_eq!(shell.detail_offset, 8);
    }

    #[test]
    fn json_parse_shell_rejects_forged_result_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that
        // is not `JsonValue` (the unit-`Ok` misuse and the
        // `Arguments`/`ProcessOutput` owner swaps included), a
        // non-enum `Err` payload, and a forged `JsonError` all
        // fail before emission.
        let json = SymbolId::from_index(71);
        let (module, _) =
            json_result_module(vec![payload_field(Type::JsonValue)], Type::Enum(json), None);
        for bad_dest in [Type::JsonValue, Type::int(), Type::Arguments] {
            let error = resolve_json_parse_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_payload in [
            Vec::new(),
            vec![payload_field(Type::Arguments)],
            vec![payload_field(Type::ProcessOutput)],
            vec![payload_field(Type::int())],
            vec![payload_field(Type::primitive(Primitive::String))],
        ] {
            let (module, dest_ty) = json_result_module(ok_payload, Type::Enum(json), None);
            let error = resolve_json_parse_shell(&module, dest_ty)
                .expect_err("wrong Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) =
            json_result_module(vec![payload_field(Type::JsonValue)], Type::int(), None);
        let error = resolve_json_parse_shell(&module, dest_ty).expect_err("non-enum Err rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut retagged = json_error_enum(json);
        retagged.variants[7].discriminant = 0;
        let (module, dest_ty) = json_result_module(
            vec![payload_field(Type::JsonValue)],
            Type::Enum(json),
            Some(retagged),
        );
        let error =
            resolve_json_parse_shell(&module, dest_ty).expect_err("forged JsonError rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");
    }

    #[test]
    fn json_typed_read_shells_read_payloads_from_metadata() {
        // Positive (ADR-030): `as_string` Ok carries `string`,
        // `as_int` Ok carries `int` and `as_bool` Ok carries
        // `bool`, each at offset 8 over a `JsonError` Err.
        let json = SymbolId::from_index(71);
        type ResolveJson = fn(&MirModule, Type) -> Result<JsonResultShell, CodegenError>;
        for (ok_ty, resolve) in [
            (
                Type::primitive(Primitive::String),
                resolve_json_as_string_shell as ResolveJson,
            ),
            (Type::int(), resolve_json_as_int_shell as ResolveJson),
            (Type::bool(), resolve_json_as_bool_shell as ResolveJson),
        ] {
            let (module, dest_ty) =
                json_result_module(vec![payload_field(ok_ty)], Type::Enum(json), None);
            let shell = resolve(&module, dest_ty).expect("typed-read shell resolves");
            assert_eq!(shell.ok_payload_ty, ok_ty, "{ok_ty}");
            assert_eq!(shell.ok_offset, 8, "{ok_ty}");
            assert_eq!(shell.detail_offset, 8, "{ok_ty}");
        }
    }

    #[test]
    fn json_typed_read_shells_reject_swapped_and_unit_ok_payloads() {
        // Negative: each typed read rejects the other reads'
        // payloads, the `JsonValue`/sealed-owner swaps, a
        // payload-carrying wrong shape and the unit-`Ok` misuse.
        let json = SymbolId::from_index(71);
        let string = Type::primitive(Primitive::String);
        type ResolveJson = fn(&MirModule, Type) -> Result<JsonResultShell, CodegenError>;
        let cases: [(ResolveJson, Type, Type); 3] = [
            (
                resolve_json_as_string_shell as ResolveJson,
                Type::int(),
                Type::bool(),
            ),
            (
                resolve_json_as_int_shell as ResolveJson,
                string,
                Type::bool(),
            ),
            (
                resolve_json_as_bool_shell as ResolveJson,
                Type::int(),
                string,
            ),
        ];
        for (resolve, wrong_one, wrong_two) in cases {
            for ok_ty in [
                wrong_one,
                wrong_two,
                Type::JsonValue,
                Type::Arguments,
                Type::ProcessOutput,
            ] {
                let (module, dest_ty) =
                    json_result_module(vec![payload_field(ok_ty)], Type::Enum(json), None);
                let error =
                    resolve(&module, dest_ty).expect_err("swapped Ok payload must be rejected");
                assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
                assert!(error.to_string().contains("`Ok` payload"), "{error}");
            }
            let (module, dest_ty) = json_result_module(Vec::new(), Type::Enum(json), None);
            let error = resolve(&module, dest_ty).expect_err("unit Ok misuse must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
    }

    #[test]
    fn json_field_at_shells_read_nested_option_from_metadata() {
        // Positive (ADR-030): Ok 0 carries the nested
        // `Option[JsonValue]` shell @8 (None 0 unit, Some 1
        // `JsonValue` @8), Err 1 carries `JsonError` @8.
        let option = SymbolId::from_index(73);
        let json = SymbolId::from_index(71);
        for resolve in [resolve_json_field_shell, resolve_json_at_shell] {
            let (module, dest_ty) =
                json_option_result_module(Type::Enum(option), Type::Enum(json), None, None);
            let shell = resolve(&module, dest_ty).expect("field/at shell resolves");
            assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
            assert_eq!(shell.option_layout, Layout { size: 16, align: 8 });
            assert_eq!(shell.json_error_layout, Layout { size: 16, align: 8 });
            assert_eq!(shell.ok_discriminant, 0);
            assert_eq!(shell.ok_offset, 8);
            assert_eq!(shell.err_discriminant, 1);
            assert_eq!(shell.err_offset, 8);
            assert_eq!(shell.wrong_kind_discriminant, 6);
            assert_eq!(shell.none_discriminant, 0);
            assert_eq!(shell.some_discriminant, 1);
            assert_eq!(shell.some_offset, 8);
        }
    }

    #[test]
    fn json_field_at_shells_reject_forged_nested_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that
        // is the bare `JsonValue` handle instead of the nested
        // `Option`, a payload-carrying `None`, a `Some` payload
        // that is not `JsonValue` (the `Arguments` /
        // `ProcessOutput` owner swaps included), a non-enum
        // `Err` payload, and a forged `JsonError` all fail.
        let option = SymbolId::from_index(73);
        let json = SymbolId::from_index(71);
        for resolve in [resolve_json_field_shell, resolve_json_at_shell] {
            let (module, _) =
                json_option_result_module(Type::Enum(option), Type::Enum(json), None, None);
            for bad_dest in [Type::JsonValue, Type::int()] {
                let error =
                    resolve(&module, bad_dest).expect_err("non-enum destination must be rejected");
                assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            }

            let (module, dest_ty) =
                json_option_result_module(Type::JsonValue, Type::Enum(json), None, None);
            let error =
                resolve(&module, dest_ty).expect_err("bare JsonValue Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Ok` payload"), "{error}");

            for some_ty in [
                Type::Arguments,
                Type::ProcessOutput,
                Type::int(),
                Type::primitive(Primitive::String),
            ] {
                let bad_option = option_enum_with(option, Vec::new(), some_ty);
                let (module, dest_ty) = json_option_result_module(
                    Type::Enum(option),
                    Type::Enum(json),
                    Some(bad_option),
                    None,
                );
                let error =
                    resolve(&module, dest_ty).expect_err("wrong Some payload must be rejected");
                assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
                assert!(error.to_string().contains("`Some` payload"), "{error}");
            }

            let bad_option =
                option_enum_with(option, vec![payload_field(Type::int())], Type::JsonValue);
            let (module, dest_ty) = json_option_result_module(
                Type::Enum(option),
                Type::Enum(json),
                Some(bad_option),
                None,
            );
            let error =
                resolve(&module, dest_ty).expect_err("payload-carrying None must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("unit"), "{error}");

            let (module, dest_ty) =
                json_option_result_module(Type::Enum(option), Type::int(), None, None);
            let error = resolve(&module, dest_ty).expect_err("non-enum Err rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Err` payload"), "{error}");

            let mut wrong_layout = json_error_enum(json);
            wrong_layout.layout = Layout { size: 8, align: 4 };
            let (module, dest_ty) = json_option_result_module(
                Type::Enum(option),
                Type::Enum(json),
                None,
                Some(wrong_layout),
            );
            let error = resolve(&module, dest_ty).expect_err("forged JsonError rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("layout"), "{error}");
        }
    }

    fn process_error_enum(symbol: SymbolId) -> MirEnum {
        enum_shell(
            symbol,
            "ProcessError",
            [
                ("InvalidPath", 0),
                ("InvalidArgument", 1),
                ("Launch", 2),
                ("Capture", 3),
                ("Wait", 4),
            ]
            .iter()
            .map(|(name, discriminant)| unit_variant(name, *discriminant))
            .collect(),
            true,
            Layout { size: 8, align: 4 },
        )
    }

    fn termination_enum(symbol: SymbolId) -> MirEnum {
        // Canonical ADR-029 shell: `Exited` tag 0 and `Signaled`
        // tag 1, each carrying one `int` payload at offset 8,
        // layout 16/8.
        enum_shell(
            symbol,
            "Termination",
            vec![
                payload_variant("Exited", 0, Type::int()),
                payload_variant("Signaled", 1, Type::int()),
            ],
            true,
            Layout { size: 16, align: 8 },
        )
    }

    fn process_result_module(
        ok_payload: Vec<MirEnumField>,
        err_ty: Type,
        process_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(80);
        let process = SymbolId::from_index(81);
        let module = module_with_enums(vec![
            result_enum_with(result, ok_payload, err_ty),
            process_error.unwrap_or_else(|| process_error_enum(process)),
        ]);
        (module, Type::Enum(result))
    }

    fn termination_module(termination: Option<MirEnum>) -> (MirModule, Type) {
        let symbol = SymbolId::from_index(82);
        let module = module_with_enums(vec![
            termination.unwrap_or_else(|| termination_enum(symbol)),
        ]);
        (module, Type::Enum(symbol))
    }

    #[test]
    fn process_run_shell_reads_process_output_result_from_metadata() {
        // Positive (ADR-029, P5.14): Ok 0 carries the sealed
        // `ProcessOutput` @8, Err 1 carries `ProcessError` @8,
        // and every `ProcessError` discriminant equals its
        // runtime `i32` tag.
        let process = SymbolId::from_index(81);
        let (module, dest_ty) = process_result_module(
            vec![payload_field(Type::ProcessOutput)],
            Type::Enum(process),
            None,
        );
        let shell = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
            .expect("run shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.process_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
        // The limit/streamed twins share this exact shell; only
        // the diagnostic label and runtime symbol differ.
        for label in ["`__process_run_with_limit`", "`__process_run_streamed`"] {
            let twin = resolve_process_run_shell(&module, dest_ty, label)
                .expect("run-family shell resolves");
            assert_eq!(twin, shell, "{label}");
        }
    }

    #[test]
    fn process_run_shell_rejects_forged_result_shapes() {
        // Negative: a non-enum destination, an `Ok` payload that
        // is not `ProcessOutput` (the unit-`Ok` and `Arguments`
        // swaps included), a non-enum `Err` payload, and a
        // `ProcessError` that is missing a variant, carries a
        // payload variant, or re-tags a variant away from its
        // runtime tag all fail before emission.
        let process = SymbolId::from_index(81);
        let output = vec![payload_field(Type::ProcessOutput)];
        let (module, _) = process_result_module(output.clone(), Type::Enum(process), None);
        for bad_dest in [Type::ProcessOutput, Type::int()] {
            let error = resolve_process_run_shell(&module, bad_dest, "__process_run")
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_payload in [
            Vec::new(),
            vec![payload_field(Type::Arguments)],
            vec![payload_field(Type::int())],
            vec![payload_field(Type::primitive(Primitive::String))],
        ] {
            let (module, dest_ty) = process_result_module(ok_payload, Type::Enum(process), None);
            let error = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
                .expect_err("wrong Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        let (module, dest_ty) = process_result_module(output.clone(), Type::int(), None);
        let error = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
            .expect_err("non-enum Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut missing_launch = process_error_enum(process);
        missing_launch
            .variants
            .retain(|variant| variant.name != "Launch");
        let (module, dest_ty) =
            process_result_module(output.clone(), Type::Enum(process), Some(missing_launch));
        let error = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
            .expect_err("missing Launch must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("Launch"), "{error}");

        let mut retagged = process_error_enum(process);
        retagged.variants[4].discriminant = 9;
        let (module, dest_ty) =
            process_result_module(output.clone(), Type::Enum(process), Some(retagged));
        let error = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
            .expect_err("re-tagged Wait must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let mut payload_capture = process_error_enum(process);
        payload_capture.variants[3].payload = vec![payload_field(Type::int())];
        let (module, dest_ty) =
            process_result_module(output, Type::Enum(process), Some(payload_capture));
        let error = resolve_process_run_shell(&module, dest_ty, "`__process_run`")
            .expect_err("payload-carrying Capture must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("unit"), "{error}");
    }

    #[test]
    fn process_status_shell_reads_termination_from_metadata() {
        // Positive (ADR-029, P5.14): `Exited` 0 and `Signaled` 1
        // each carry one `int` payload at offset 8 over the
        // canonical 16/8 layout, and each discriminant equals
        // its runtime `i32` termination tag.
        let (module, dest_ty) = termination_module(None);
        let shell = resolve_process_status_shell(&module, dest_ty).expect("status shell resolves");
        assert_eq!(shell.layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.exited_discriminant, 0);
        assert_eq!(shell.exited_offset, 8);
        assert_eq!(shell.signaled_discriminant, 1);
        assert_eq!(shell.signaled_offset, 8);
    }

    #[test]
    fn process_status_shell_rejects_forged_termination_shapes() {
        // Negative: a non-enum destination, a missing variant, a
        // re-tagged variant, a unit variant, a wrong payload
        // type and a multi-field payload all fail before
        // emission.
        let termination = SymbolId::from_index(82);
        let (module, _) = termination_module(None);
        for bad_dest in [Type::ProcessOutput, Type::int()] {
            let error = resolve_process_status_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }

        let mut missing = termination_enum(termination);
        missing
            .variants
            .retain(|variant| variant.name != "Signaled");
        let (module, dest_ty) = termination_module(Some(missing));
        let error = resolve_process_status_shell(&module, dest_ty)
            .expect_err("missing Signaled must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("Signaled"), "{error}");

        let mut retagged = termination_enum(termination);
        retagged.variants[1].discriminant = 7;
        let (module, dest_ty) = termination_module(Some(retagged));
        let error = resolve_process_status_shell(&module, dest_ty)
            .expect_err("re-tagged Signaled must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let mut unit_exited = termination_enum(termination);
        unit_exited.variants[0].payload = Vec::new();
        let (module, dest_ty) = termination_module(Some(unit_exited));
        let error = resolve_process_status_shell(&module, dest_ty)
            .expect_err("unit Exited must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");

        let mut wrong_ty = termination_enum(termination);
        wrong_ty.variants[0].payload[0].ty = Type::primitive(Primitive::String);
        let (module, dest_ty) = termination_module(Some(wrong_ty));
        let error = resolve_process_status_shell(&module, dest_ty)
            .expect_err("string Exited payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`int`"), "{error}");

        let mut wide = termination_enum(termination);
        wide.variants[1].payload.push(MirEnumField {
            ty: Type::int(),
            offset: 16,
        });
        let (module, dest_ty) = termination_module(Some(wide));
        let error = resolve_process_status_shell(&module, dest_ty)
            .expect_err("two-field Signaled payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
    }

    #[test]
    fn process_spawn_shell_reads_child_result_from_metadata() {
        // Positive (ADR-031): Ok 0 carries the sealed `Child`
        // @8, Err 1 carries `ProcessError` @8, and every
        // `ProcessError` discriminant equals its runtime `i32`
        // tag. The spawn shell is the run-family shell with a
        // `Child` payload, nothing else differs.
        let process = SymbolId::from_index(81);
        let (module, dest_ty) =
            process_result_module(vec![payload_field(Type::Child)], Type::Enum(process), None);
        let shell = resolve_process_spawn_shell(&module, dest_ty).expect("spawn shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.process_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
    }

    #[test]
    fn process_spawn_and_pump_shells_reject_forged_result_shapes() {
        // Negative: for `spawn`, an `Ok` payload that is not
        // `Child` (the `ProcessOutput` run-family swap in
        // particular: a run handle must never materialize as a
        // child) and, for `pump`, an `Ok` payload that is not
        // `int` (the `Child` swap included) fail before
        // emission; a non-enum `Err` payload and a re-tagged
        // `ProcessError` fail the same way for both.
        let process = SymbolId::from_index(81);
        let (module, _) =
            process_result_module(vec![payload_field(Type::Child)], Type::Enum(process), None);
        for bad_dest in [Type::Child, Type::int()] {
            let error = resolve_process_spawn_shell(&module, bad_dest)
                .expect_err("non-enum destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
        for ok_ty in [Type::ProcessOutput, Type::int(), Type::Arguments] {
            let (module, dest_ty) =
                process_result_module(vec![payload_field(ok_ty)], Type::Enum(process), None);
            let error = resolve_process_spawn_shell(&module, dest_ty)
                .expect_err("wrong spawn Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Ok` payload"), "{error}");
            assert!(error.to_string().contains("Child"), "{error}");
        }
        // Positive pump shape, then the `Child` swap negative.
        let (module, dest_ty) =
            process_result_module(vec![payload_field(Type::int())], Type::Enum(process), None);
        let shell = resolve_process_result_shell(&module, dest_ty, "`__process_pump`", Type::int())
            .expect("pump shell resolves");
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.ok_offset, 8);
        let (module, dest_ty) =
            process_result_module(vec![payload_field(Type::Child)], Type::Enum(process), None);
        let error = resolve_process_result_shell(&module, dest_ty, "`__process_pump`", Type::int())
            .expect_err("Child pump Ok payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Ok` payload"), "{error}");

        let (module, dest_ty) =
            process_result_module(vec![payload_field(Type::Child)], Type::int(), None);
        let error = resolve_process_spawn_shell(&module, dest_ty)
            .expect_err("non-enum Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        let mut retagged = process_error_enum(process);
        retagged.variants[4].discriminant = 9;
        let (module, dest_ty) = process_result_module(
            vec![payload_field(Type::Child)],
            Type::Enum(process),
            Some(retagged),
        );
        let error = resolve_process_spawn_shell(&module, dest_ty)
            .expect_err("re-tagged Wait must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");
    }

    fn finish_result_module(
        ok_ty: Type,
        err_ty: Type,
        termination: Option<MirEnum>,
        process_error: Option<MirEnum>,
    ) -> (MirModule, Type) {
        let result = SymbolId::from_index(90);
        let term = SymbolId::from_index(91);
        let process = SymbolId::from_index(92);
        let module = module_with_enums(vec![
            result_enum_with(result, vec![payload_field(ok_ty)], err_ty),
            termination.unwrap_or_else(|| termination_enum(term)),
            process_error.unwrap_or_else(|| process_error_enum(process)),
        ]);
        (module, Type::Enum(result))
    }

    #[test]
    fn process_finish_and_close_shells_read_result_shapes_from_metadata() {
        // Positive (ADR-031): `finish`/`cancel` Ok 0 carries the
        // nested `Termination` shell (Exited 0 / Signaled 1, one
        // `int` @8 each) and Err 1 carries `ProcessError` @8;
        // `close_stdin` Ok 0 is unit and Err 1 carries
        // `ProcessError` @8, with every `ProcessError`
        // discriminant equal to its runtime `i32` tag.
        let term = SymbolId::from_index(91);
        let process = SymbolId::from_index(92);
        let (module, dest_ty) =
            finish_result_module(Type::Enum(term), Type::Enum(process), None, None);
        for op in ["`__process_finish`", "`__process_cancel`"] {
            let shell = resolve_process_finish_shell(&module, dest_ty, op).expect("finish shell");
            assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
            assert_eq!(shell.process_error_layout, Layout { size: 8, align: 4 });
            assert_eq!(shell.ok_discriminant, 0);
            assert_eq!(shell.ok_offset, 8);
            assert_eq!(shell.err_discriminant, 1);
            assert_eq!(shell.err_offset, 8);
            assert_eq!(shell.termination_layout, Layout { size: 16, align: 8 });
            assert_eq!(shell.exited_discriminant, 0);
            assert_eq!(shell.exited_offset, 8);
            assert_eq!(shell.signaled_discriminant, 1);
            assert_eq!(shell.signaled_offset, 8);
        }

        // `process_result_module` interns its `ProcessError` at
        // symbol 81.
        let (module, dest_ty) =
            process_result_module(Vec::new(), Type::Enum(SymbolId::from_index(81)), None);
        let shell =
            resolve_process_close_stdin_shell(&module, dest_ty).expect("close shell resolves");
        assert_eq!(shell.result_layout, Layout { size: 16, align: 8 });
        assert_eq!(shell.process_error_layout, Layout { size: 8, align: 4 });
        assert_eq!(shell.ok_discriminant, 0);
        assert_eq!(shell.err_discriminant, 1);
        assert_eq!(shell.err_offset, 8);
    }

    #[test]
    fn process_finish_and_close_shells_reject_forged_result_shapes() {
        // Negative: a `finish` `Ok` payload that is not the
        // canonical `Termination` enum (a scalar, a `Child`, or
        // the `ProcessError` enum swapped in), a re-tagged
        // `Termination` variant, a non-enum `Err` payload, and
        // a `close_stdin` `Ok` carrying any payload at all
        // (the `void`-typed field included) fail before
        // emission.
        let term = SymbolId::from_index(91);
        let process = SymbolId::from_index(92);
        for ok_ty in [Type::int(), Type::Child, Type::Enum(process)] {
            let (module, dest_ty) = finish_result_module(ok_ty, Type::Enum(process), None, None);
            let error = resolve_process_finish_shell(&module, dest_ty, "`__process_finish`")
                .expect_err("wrong finish Ok payload must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("`Ok` payload"), "{error}");
        }

        let mut retagged = termination_enum(term);
        retagged.variants[1].discriminant = 7;
        let (module, dest_ty) =
            finish_result_module(Type::Enum(term), Type::Enum(process), Some(retagged), None);
        let error = resolve_process_finish_shell(&module, dest_ty, "`__process_finish`")
            .expect_err("re-tagged Signaled must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("discriminant"), "{error}");

        let (module, dest_ty) = finish_result_module(Type::Enum(term), Type::int(), None, None);
        let error = resolve_process_finish_shell(&module, dest_ty, "`__process_cancel`")
            .expect_err("non-enum finish Err payload must be rejected");
        assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("`Err` payload"), "{error}");

        for ok_payload in [
            vec![payload_field(Type::void())],
            vec![payload_field(Type::int())],
            vec![payload_field(Type::Child)],
        ] {
            let (module, dest_ty) =
                process_result_module(ok_payload, Type::Enum(SymbolId::from_index(81)), None);
            let error = resolve_process_close_stdin_shell(&module, dest_ty)
                .expect_err("payload-carrying close Ok must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains("unit"), "{error}");
        }
        for bad_dest in [Type::Child, Type::int()] {
            let error = resolve_process_close_stdin_shell(&module, bad_dest)
                .expect_err("non-enum close destination must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
        }
    }

    #[test]
    fn child_containment_is_transitive_through_aggregates() {
        // Positive/negative (ADR-031): `Child` itself, a struct
        // field, a struct nested in a struct, an enum payload
        // and an array element all contain `Child` (so
        // `emit_clone` rejects every clone of them); plain
        // scalars, other sealed handles and child-free
        // aggregates do not. A self-referencing child-free
        // aggregate terminates the walk.
        let mut module = descriptor_module();
        let wrapper = SymbolId::from_index(10);
        let outer = SymbolId::from_index(11);
        let plain = SymbolId::from_index(12);
        let recursive = SymbolId::from_index(13);
        let option_like = SymbolId::from_index(14);
        module.structs.push(MirStruct {
            symbol: wrapper,
            name: "Wrapper".to_owned(),
            fields: vec![MirField {
                name: "child".to_owned(),
                ty: Type::Child,
                offset: 0,
            }],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        });
        module.structs.push(MirStruct {
            symbol: outer,
            name: "Outer".to_owned(),
            fields: vec![MirField {
                name: "inner".to_owned(),
                ty: Type::Struct(wrapper),
                offset: 0,
            }],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        });
        module.structs.push(MirStruct {
            symbol: plain,
            name: "Plain".to_owned(),
            fields: vec![MirField {
                name: "x".to_owned(),
                ty: Type::int(),
                offset: 0,
            }],
            copyable: true,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        });
        module.structs.push(MirStruct {
            symbol: recursive,
            name: "Recursive".to_owned(),
            fields: vec![MirField {
                name: "next".to_owned(),
                ty: Type::Struct(recursive),
                offset: 0,
            }],
            copyable: false,
            layout: Layout { size: 8, align: 8 },
            destruction_hook: None,
            collection: None,
        });
        module.enums.push(MirEnum {
            symbol: option_like,
            name: "MaybeChild".to_owned(),
            variants: vec![
                MirVariant {
                    name: "None".to_owned(),
                    discriminant: 0,
                    payload: Vec::new(),
                },
                MirVariant {
                    name: "Some".to_owned(),
                    discriminant: 1,
                    payload: vec![MirEnumField {
                        ty: Type::Child,
                        offset: 8,
                    }],
                },
            ],
            copyable: false,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        });
        assert!(type_contains_child(&module, Type::Child));
        assert!(type_contains_child(&module, Type::Struct(wrapper)));
        assert!(type_contains_child(&module, Type::Struct(outer)));
        assert!(type_contains_child(&module, Type::Enum(option_like)));
        assert!(type_contains_child(
            &module,
            Type::Array {
                element: ArrayElement::Struct(wrapper),
                length: 2,
            }
        ));
        assert!(!type_contains_child(&module, Type::Struct(plain)));
        assert!(!type_contains_child(&module, Type::Struct(recursive)));
        assert!(!type_contains_child(&module, Type::int()));
        assert!(!type_contains_child(
            &module,
            Type::primitive(Primitive::String)
        ));
        assert!(!type_contains_child(&module, Type::ProcessOutput));
        assert!(!type_contains_child(&module, Type::JsonValue));
    }

    #[test]
    fn struct_descriptors_nest_the_child_drop_only_leaf() {
        // ADR-031: a struct holding a `Child` field nests leaf 9
        // at the field offset, so dropping the aggregate runs
        // the child destructor through the generic dispatch
        // (direct `Child` drops call `yom_child_drop` instead);
        // cloning the aggregate is rejected by `emit_clone`.
        let holder = SymbolId::from_index(20);
        let module = MirModule {
            structs: vec![MirStruct {
                symbol: holder,
                name: "Holder".to_owned(),
                fields: vec![
                    MirField {
                        name: "tag".to_owned(),
                        ty: Type::primitive(Primitive::U8),
                        offset: 0,
                    },
                    MirField {
                        name: "child".to_owned(),
                        ty: Type::Child,
                        offset: 8,
                    },
                ],
                copyable: false,
                layout: Layout { size: 16, align: 8 },
                destruction_hook: None,
                collection: None,
            }],
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        };
        let bytes = descriptor_bytes(&module, Type::Struct(holder))
            .expect("holder descriptor")
            .expect("heap struct descriptor");
        assert_eq!(bytes[6], 3, "struct kind");
        assert_eq!(read_u32(&bytes, 8), 1, "one heap child");
        assert_eq!(read_u32(&bytes, 16), 8, "child field offset");
        assert_eq!(read_u32(&bytes, 20), 16, "child descriptor length");
        assert_eq!(bytes[16 + 8 + 6], 9, "child leaf kind");
        assert!(type_contains_child(&module, Type::Struct(holder)));
    }
}
