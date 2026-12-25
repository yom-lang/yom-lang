//! Target machine types, C-ABI signatures and runtime symbol declarations.

use cranelift_codegen::ir::{AbiParam, Type as MachineType, types};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use yom_types::{Primitive, Type};

use crate::CodegenError;

/// Maps a Yom type to its Cranelift machine type (`None` for `void`/error).
pub(crate) fn machine_type(ty: Type) -> Option<MachineType> {
    match ty.as_primitive()? {
        Primitive::Bool | Primitive::I8 | Primitive::U8 => Some(types::I8),
        Primitive::I16 | Primitive::U16 => Some(types::I16),
        Primitive::I32 | Primitive::U32 => Some(types::I32),
        Primitive::Int | Primitive::I64 | Primitive::U64 | Primitive::Usize | Primitive::String => {
            Some(types::I64)
        }
        Primitive::F32 => Some(types::F32),
        Primitive::F64 | Primitive::Float => Some(types::F64),
        Primitive::Void => None,
    }
}

/// The Cranelift types of the runtime helper imports.
pub(crate) struct RuntimeSymbols {
    pub(crate) print_bool: FuncId,
    pub(crate) print_int: FuncId,
    pub(crate) print_uint: FuncId,
    pub(crate) print_f32: FuncId,
    pub(crate) print_f64: FuncId,
    pub(crate) trap: FuncId,
    pub(crate) contract_trap: FuncId,
    pub(crate) puts: FuncId,
    pub(crate) strcmp: FuncId,
}

fn declare_import(
    module: &mut ObjectModule,
    name: &str,
    params: &[MachineType],
    returns: Option<MachineType>,
) -> Result<FuncId, CodegenError> {
    let mut signature = module.make_signature();
    for param in params {
        signature.params.push(AbiParam::new(*param));
    }
    if let Some(return_type) = returns {
        signature.returns.push(AbiParam::new(return_type));
    }
    module
        .declare_function(name, Linkage::Import, &signature)
        .map_err(|error| CodegenError::Module(error.to_string()))
}

impl RuntimeSymbols {
    /// Declares the minimal runtime and libc helper imports.
    pub(crate) fn declare(module: &mut ObjectModule) -> Result<Self, CodegenError> {
        Ok(Self {
            print_bool: declare_import(module, "yom_print_bool", &[types::I64], None)?,
            print_int: declare_import(module, "yom_print_int", &[types::I64], None)?,
            print_uint: declare_import(module, "yom_print_uint", &[types::I64], None)?,
            print_f32: declare_import(module, "yom_print_f32", &[types::F32], None)?,
            print_f64: declare_import(module, "yom_print_f64", &[types::F64], None)?,
            trap: declare_import(
                module,
                "yom_trap",
                &[types::I64, types::I64, types::I64],
                None,
            )?,
            contract_trap: declare_import(
                module,
                "yom_contract_trap",
                &[types::I64, types::I64, types::I64, types::I64],
                None,
            )?,
            puts: declare_import(module, "puts", &[types::I64], Some(types::I32))?,
            strcmp: declare_import(
                module,
                "strcmp",
                &[types::I64, types::I64],
                Some(types::I32),
            )?,
        })
    }
}
