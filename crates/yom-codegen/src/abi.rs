//! Target machine types, C-ABI signatures and runtime symbol declarations.

use cranelift_codegen::ir::{AbiParam, Type as MachineType, types};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use yom_types::{Primitive, Type};

use crate::CodegenError;
use crate::target::Target;

/// Maps a Yom type to its Cranelift machine type on `target`.
///
/// Fixed-width scalars keep their width on every described target. Types
/// represented by a pointer-sized handle (`usize`, owned `string`/`buffer`
/// handles and aggregate handles) instead follow the target's pointer
/// width, which is how the layout/ABI separation stays in one place: both
/// described x86-64 targets use 8-byte pointers, so they map to `i64` here.
pub(crate) fn machine_type_for_target(target: Target, ty: Type) -> Option<MachineType> {
    let pointer = pointer_machine_type(target);
    match ty {
        Type::Primitive(Primitive::Bool | Primitive::I8 | Primitive::U8) => Some(types::I8),
        Type::Primitive(Primitive::I16 | Primitive::U16) => Some(types::I16),
        Type::Primitive(Primitive::I32 | Primitive::U32) => Some(types::I32),
        Type::Primitive(Primitive::Int | Primitive::I64 | Primitive::U64) => Some(types::I64),
        Type::Primitive(Primitive::Usize | Primitive::String | Primitive::Buffer) => pointer,
        Type::Primitive(Primitive::F32) => Some(types::F32),
        Type::Primitive(Primitive::F64 | Primitive::Float) => Some(types::F64),
        Type::Primitive(Primitive::Void) | Type::Error => None,
        Type::Struct(_) | Type::Enum(_) | Type::Array { .. } => pointer,
        // ADR-029 sealed owned handles cross the ABI as the same
        // pointer-sized handle values as `string`/`buffer`; neither is
        // a primitive or an array element, and no foreign call is
        // declared for them at this checkpoint.
        Type::Arguments | Type::ProcessOutput => pointer,
    }
}

/// The Cranelift integer type used for a raw pointer on `target`, or `None`
/// for a pointer width this codegen cannot represent (none today).
pub(crate) fn pointer_machine_type(target: Target) -> Option<MachineType> {
    match target.pointer_bytes() {
        8 => Some(types::I64),
        _ => None,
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
    pub(crate) contract_trap_details: FuncId,
    pub(crate) assert_int: FuncId,
    pub(crate) puts: FuncId,
    pub(crate) strcmp: FuncId,
    pub(crate) alloc: FuncId,
    pub(crate) free: FuncId,
    pub(crate) alloc_count: FuncId,
    pub(crate) free_count: FuncId,
    pub(crate) live_allocations: FuncId,
    pub(crate) check_leaks: FuncId,
    pub(crate) string_new: FuncId,
    pub(crate) string_concat: FuncId,
    pub(crate) string_len: FuncId,
    pub(crate) int_to_string: FuncId,
    pub(crate) monotonic_ns: FuncId,
    pub(crate) unix_ns: FuncId,
    pub(crate) read_line: FuncId,
    pub(crate) string_byte_at: FuncId,
    pub(crate) string_slice: FuncId,
    pub(crate) buffer_new: FuncId,
    pub(crate) buffer_push: FuncId,
    pub(crate) buffer_get: FuncId,
    pub(crate) buffer_len: FuncId,
    pub(crate) write_stream: FuncId,
    pub(crate) decode_utf8: FuncId,
    pub(crate) encode_utf8: FuncId,
    pub(crate) drop_value: FuncId,
    pub(crate) clone_value: FuncId,
}

fn declare_import(
    module: &mut ObjectModule,
    target: Target,
    name: &str,
    params: &[MachineType],
    returns: Option<MachineType>,
) -> Result<FuncId, CodegenError> {
    let mut signature = module.make_signature();
    signature.call_conv = crate::call_conv_for_target(target);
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

/// Declares the Windows-only `void yom_runtime_init(void)` runtime import
/// (ADR-026).
///
/// The runtime archive provides the definition (it puts the three CRT
/// streams into binary mode once, before generated code performs any I/O);
/// codegen only references it. Declared through `declare_import`, so the
/// signature takes the selected target's C calling convention (Windows
/// x64) like every other runtime import. Emission declares it lazily,
/// only while building a Windows entry wrapper, so Linux objects and
/// Windows library objects (`EntryPoint::None`) carry no such import.
/// Requesting it for any other target is an internal
/// `CodegenError::Unsupported`.
pub(crate) fn declare_runtime_init(
    module: &mut ObjectModule,
    target: Target,
) -> Result<FuncId, CodegenError> {
    if target != Target::WindowsX86_64 {
        return Err(CodegenError::Unsupported(format!(
            "yom_runtime_init is only declared for Windows targets, not `{}`",
            target.triple()
        )));
    }
    declare_import(module, target, "yom_runtime_init", &[], None)
}

/// Declares the raw startup snapshot capture import (ADR-029).
///
/// The runtime archive provides the definition: on Linux
/// `void yom_startup_capture(int argc, char **argv)`, on Windows MSVC
/// `void yom_startup_capture(int argc, wchar_t **argv)` — both are the
/// machine signature `(i32, pointer)` declared here through the
/// selected target's C calling convention. Emission declares it
/// lazily, only while building a native entry wrapper (the same
/// discipline as [`declare_runtime_init`]), so `EntryPoint::None`
/// library objects carry no startup reference. This checkpoint emits
/// no calls to the `yom_startup_count`/`yom_startup_at`/
/// `yom_startup_length` accessors: the snapshot is captured and
/// released around the Yom callee, but no public Yom builtin reads it
/// yet.
pub(crate) fn declare_startup_capture(
    module: &mut ObjectModule,
    target: Target,
) -> Result<FuncId, CodegenError> {
    declare_import(
        module,
        target,
        "yom_startup_capture",
        &[types::I32, types::I64],
        None,
    )
}

/// Declares the snapshot release import (ADR-029):
/// `void yom_startup_release(void)`, freeing every tracked allocation
/// the capture made. Declared lazily beside
/// [`declare_startup_capture`], only for entry wrappers, where it is
/// called after a normal callee return and before `yom_check_leaks`.
pub(crate) fn declare_startup_release(
    module: &mut ObjectModule,
    target: Target,
) -> Result<FuncId, CodegenError> {
    declare_import(module, target, "yom_startup_release", &[], None)
}

impl RuntimeSymbols {
    /// Declares the minimal runtime and libc helper imports.
    pub(crate) fn declare(module: &mut ObjectModule, target: Target) -> Result<Self, CodegenError> {
        Ok(Self {
            print_bool: declare_import(module, target, "yom_print_bool", &[types::I64], None)?,
            print_int: declare_import(module, target, "yom_print_int", &[types::I64], None)?,
            print_uint: declare_import(module, target, "yom_print_uint", &[types::I64], None)?,
            print_f32: declare_import(module, target, "yom_print_f32", &[types::F32], None)?,
            print_f64: declare_import(module, target, "yom_print_f64", &[types::F64], None)?,
            trap: declare_import(
                module,
                target,
                "yom_trap",
                &[types::I64, types::I64, types::I64],
                None,
            )?,
            contract_trap: declare_import(
                module,
                target,
                "yom_contract_trap",
                &[types::I64, types::I64, types::I64, types::I64],
                None,
            )?,
            // ADR-025 (P3.33): `void yom_contract_trap_details(
            // int64_t kind, const char *function, int64_t line,
            // int64_t column, const char *labels,
            // uint64_t unsigned_mask, uint64_t left, uint64_t right,
            // uint64_t v0, uint64_t v1, uint64_t v2, uint64_t v3)`,
            // declared through the selected target's C calling
            // convention like every other runtime import.
            contract_trap_details: declare_import(
                module,
                target,
                "yom_contract_trap_details",
                &[types::I64; 12],
                None,
            )?,
            // ADR-027 (P3.40): `void yom_assert_int(int64_t actual,
            // int64_t expected, int64_t invert, int64_t line,
            // int64_t column)` for bundled `std.testing` integer
            // assertions; returns normally when the check passes and
            // otherwise prints the actual/expected detail to stdout
            // before trapping as an assertion failure at the caller's
            // line/column. Declared through the selected target's C
            // calling convention like every other runtime import.
            assert_int: declare_import(module, target, "yom_assert_int", &[types::I64; 5], None)?,
            puts: declare_import(module, target, "puts", &[types::I64], Some(types::I32))?,
            strcmp: declare_import(
                module,
                target,
                "strcmp",
                &[types::I64, types::I64],
                Some(types::I32),
            )?,
            alloc: declare_import(
                module,
                target,
                "yom_alloc",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            free: declare_import(module, target, "yom_free", &[types::I64], None)?,
            alloc_count: declare_import(module, target, "yom_alloc_count", &[], Some(types::I64))?,
            free_count: declare_import(module, target, "yom_free_count", &[], Some(types::I64))?,
            live_allocations: declare_import(
                module,
                target,
                "yom_live_allocations",
                &[],
                Some(types::I64),
            )?,
            check_leaks: declare_import(module, target, "yom_check_leaks", &[], None)?,
            string_new: declare_import(
                module,
                target,
                "yom_string_new",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            string_concat: declare_import(
                module,
                target,
                "yom_string_concat",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            string_len: declare_import(
                module,
                target,
                "yom_string_len",
                &[types::I64],
                Some(types::I64),
            )?,
            int_to_string: declare_import(
                module,
                target,
                "yom_int_to_string",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            monotonic_ns: declare_import(
                module,
                target,
                "yom_monotonic_ns",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            unix_ns: declare_import(
                module,
                target,
                "yom_unix_ns",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            read_line: declare_import(
                module,
                target,
                "yom_read_line",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            string_byte_at: declare_import(
                module,
                target,
                "yom_string_byte_at",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            string_slice: declare_import(
                module,
                target,
                "yom_string_slice",
                &[types::I64, types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            buffer_new: declare_import(
                module,
                target,
                "yom_buffer_new",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            buffer_push: declare_import(
                module,
                target,
                "yom_buffer_push",
                &[types::I64, types::I64, types::I64, types::I64],
                None,
            )?,
            buffer_get: declare_import(
                module,
                target,
                "yom_buffer_get",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            decode_utf8: declare_import(
                module,
                target,
                "yom_decode_utf8",
                &[types::I64; 3],
                Some(types::I64),
            )?,
            encode_utf8: declare_import(
                module,
                target,
                "yom_encode_utf8",
                &[types::I64; 3],
                Some(types::I64),
            )?,
            write_stream: declare_import(
                module,
                target,
                "yom_write_stream",
                &[types::I64; 2],
                Some(types::I64),
            )?,
            buffer_len: declare_import(
                module,
                target,
                "yom_buffer_len",
                &[types::I64],
                Some(types::I64),
            )?,
            drop_value: declare_import(
                module,
                target,
                "yom_drop_value",
                &[types::I64, types::I64],
                None,
            )?,
            clone_value: declare_import(
                module,
                target,
                "yom_clone_value",
                &[types::I64, types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
        })
    }
}
