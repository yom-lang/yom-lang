//! Target machine types, C-ABI signatures and runtime symbol declarations.

use cranelift_codegen::ir::{AbiParam, Type as MachineType, types};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use yom_source::SourceSpan;
use yom_types::{CanonicalType, EnvOp, ExternalFunctionInfo, Primitive, Type};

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
        // declared for them at this checkpoint. ADR-030 `JsonValue`
        // is the same kind of sealed pointer-sized handle. ADR-031
        // `Child` is a fourth sealed pointer-sized handle: every
        // pointer argument is the handle value itself (never a
        // pointer to the caller's local slot), and there is no
        // clone operation for it at any nesting depth.
        Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => pointer,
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
    pub(crate) print_string: FuncId,
    pub(crate) string_different: FuncId,
    pub(crate) string_compare: FuncId,
    pub(crate) alloc: FuncId,
    pub(crate) free: FuncId,
    pub(crate) alloc_count: FuncId,
    pub(crate) free_count: FuncId,
    pub(crate) live_allocations: FuncId,
    pub(crate) check_leaks: FuncId,
    pub(crate) string_new: FuncId,
    pub(crate) string_concat: FuncId,
    pub(crate) string_len: FuncId,
    pub(crate) string_clone: FuncId,
    pub(crate) hash_int: FuncId,
    pub(crate) hash_string: FuncId,
    pub(crate) int_to_string: FuncId,
    pub(crate) uint_to_string: FuncId,
    pub(crate) bool_to_string: FuncId,
    pub(crate) f64_to_string: FuncId,
    pub(crate) monotonic_ns: FuncId,
    pub(crate) unix_ns: FuncId,
    pub(crate) read_line: FuncId,
    pub(crate) string_byte_at: FuncId,
    pub(crate) string_slice: FuncId,
    pub(crate) buffer_new: FuncId,
    pub(crate) buffer_push: FuncId,
    pub(crate) buffer_get: FuncId,
    pub(crate) buffer_len: FuncId,
    pub(crate) buffer_data: FuncId,
    pub(crate) foreign_copy: FuncId,
    pub(crate) list_new: FuncId,
    pub(crate) list_len: FuncId,
    pub(crate) list_push: FuncId,
    pub(crate) list_pop: FuncId,
    pub(crate) list_remove_at: FuncId,
    pub(crate) list_insert: FuncId,
    pub(crate) list_get_copy: FuncId,
    pub(crate) list_set_copy: FuncId,
    pub(crate) list_contains: FuncId,
    pub(crate) list_clear: FuncId,
    pub(crate) array_iter_next: FuncId,
    pub(crate) list_iter_next: FuncId,
    pub(crate) map_iter_next: FuncId,
    pub(crate) set_iter_next: FuncId,
    pub(crate) array_write_back: FuncId,
    pub(crate) list_write_back: FuncId,
    pub(crate) map_new: FuncId,
    pub(crate) map_len: FuncId,
    pub(crate) map_insert: FuncId,
    pub(crate) map_remove: FuncId,
    pub(crate) map_contains_key: FuncId,
    pub(crate) map_get_copy: FuncId,
    pub(crate) map_clear: FuncId,
    pub(crate) set_new: FuncId,
    pub(crate) set_len: FuncId,
    pub(crate) set_insert: FuncId,
    pub(crate) set_remove: FuncId,
    pub(crate) set_contains: FuncId,
    pub(crate) set_clear: FuncId,
    pub(crate) write_stream: FuncId,
    pub(crate) decode_utf8: FuncId,
    pub(crate) encode_utf8: FuncId,
    pub(crate) drop_value: FuncId,
    pub(crate) clone_value: FuncId,
    // ADR-029 argument checkpoint: the five trusted `EnvOp` runtime
    // helpers. `arguments_from_startup` is the new startup decode
    // (`yom_arguments_from_startup`); the other four are the sealed
    // storage helpers declared here for the first time so generated
    // code can reach them only through a verified `CallTarget::Env`.
    pub(crate) arguments_from_startup: FuncId,
    pub(crate) arguments_new: FuncId,
    pub(crate) arguments_append: FuncId,
    pub(crate) arguments_count: FuncId,
    pub(crate) arguments_at: FuncId,
    // Production OS adapters (P5.11/P5.13): the environment lookup
    // and text-file helpers, declared through the same table so
    // generated code can reach them only through a verified
    // `CallTarget::Env`.
    pub(crate) env_get: FuncId,
    pub(crate) fs_read_bytes: FuncId,
    pub(crate) fs_write_bytes: FuncId,
    pub(crate) buffer_store: FuncId,
    pub(crate) buffer_reserve: FuncId,
    pub(crate) buffer_append_range: FuncId,
    pub(crate) buffer_copy_within: FuncId,
    pub(crate) fs_read_text: FuncId,
    pub(crate) fs_write_text: FuncId,
    // ADR-030 production JSON adapters (P5.15): the eight trusted
    // JSON runtime helpers, declared through the same table so
    // generated code can reach them only through a verified
    // `CallTarget::Env`. `yom_json_clone`/`yom_json_drop` are not
    // declared here: like the ADR-029 sealed owners (descriptor
    // kinds 6/7), `JsonValue` clone/drop reach the runtime through
    // the generic `yom_clone_value`/`yom_drop_value` descriptor
    // dispatch, which routes the kind-8 leaf to those helpers.
    pub(crate) json_parse: FuncId,
    pub(crate) json_serialize: FuncId,
    pub(crate) json_field: FuncId,
    pub(crate) json_at: FuncId,
    pub(crate) json_as_string: FuncId,
    pub(crate) json_as_int: FuncId,
    pub(crate) json_as_bool: FuncId,
    pub(crate) json_is_null: FuncId,
    // Production process adapters (P5.14): the six trusted process
    // runtime helpers, declared through the same table so generated
    // code can reach them only through a verified `CallTarget::Env`.
    // The run family shares one C ABI shape with no `L, C` pair:
    // `int32_t yom_process_run(const char *, const YomArguments *,
    // YomProcessOutput **)`, its explicit-budget twin
    // `yom_process_run_with_limit(..., int64_t, ...)` and its
    // streamed twin `yom_process_run_streamed` (same signature as
    // `run`); the stream copies return fresh buffers, and
    // `int32_t yom_process_status(const YomProcessOutput *, int64_t *)`
    // returns the termination tag.
    pub(crate) process_run: FuncId,
    pub(crate) process_run_with_limit: FuncId,
    pub(crate) process_run_streamed: FuncId,
    pub(crate) process_stdout: FuncId,
    pub(crate) process_stderr: FuncId,
    pub(crate) process_status: FuncId,
    // ADR-031 interactive child processes: the ten trusted
    // `EnvOp` runtime helpers declared through the same table so
    // generated code can reach them only through a verified
    // `CallTarget::Env`, plus the child destructor below. Every
    // child pointer argument is the borrowed handle value (never
    // a pointer to the caller's local slot); explicit out
    // parameters are the only other pointers. Result operations
    // return the C `i32` status (`-1` success, otherwise the
    // exact nonnegative `ProcessError` tag), the chunk copies
    // are the only operations carrying an `L, C` pair, and the
    // three predicates return `i32` 0/1.
    pub(crate) process_spawn: FuncId,
    pub(crate) process_pump: FuncId,
    pub(crate) process_stdout_chunk: FuncId,
    pub(crate) process_stderr_chunk: FuncId,
    pub(crate) process_close_stdin: FuncId,
    pub(crate) process_exited: FuncId,
    pub(crate) process_done: FuncId,
    pub(crate) process_finish: FuncId,
    pub(crate) process_cancel: FuncId,
    pub(crate) process_stdin_closed: FuncId,
    // ADR-031: `void yom_child_drop(YomChild *)` drops one owned
    // child handle (close owned pipes, terminate a still-live
    // direct child, reap if unreaped). It is not an `EnvOp`: no
    // Yom source operation calls it, emission reaches it only
    // from the drop of a direct `Child` owner, and there is no
    // clone symbol for `Child` at any nesting depth.
    pub(crate) child_drop: FuncId,
}

pub(crate) fn declare_import(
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

/// ADR-048 uses actual C classes, including SysV narrow argument extension.
pub(crate) fn declare_frame_import(
    module: &mut ObjectModule,
    target: Target,
    name: &str,
    params: &[Primitive],
) -> Result<FuncId, CodegenError> {
    let mut signature = module.make_signature();
    signature.call_conv = crate::call_conv_for_target(target);
    for &ty in params {
        let machine = machine_type_for_target(target, Type::Primitive(ty))
            .ok_or_else(|| CodegenError::Unsupported("invalid frame input type".into()))?;
        let param = AbiParam::new(machine);
        signature.params.push(match ty {
            Primitive::I8 | Primitive::I16 => param.sext(),
            Primitive::U8 | Primitive::U16 | Primitive::Bool => param.uext(),
            _ => param,
        });
        if matches!(ty, Primitive::String | Primitive::Buffer) {
            signature.params.push(AbiParam::new(types::I64));
        }
    }
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I32));
    module
        .declare_function(name, Linkage::Import, &signature)
        .map_err(|error| CodegenError::Module(error.to_string()))
}

/// Declares one validated native-package foreign symbol import
/// with the target C convention. All expanded arguments (including
/// pointers on both x64 hosts) are 64-bit; status is int32_t.
pub(crate) fn declare_foreign_import(
    module: &mut ObjectModule,
    target: Target,
    name: &str,
    words: usize,
) -> Result<FuncId, CodegenError> {
    declare_import(
        module,
        target,
        name,
        &vec![types::I64; words],
        Some(types::I32),
    )
}

/// Returns the runtime C symbol for a trusted OS operation
/// (ADR-029). This is codegen's only name table: emission and
/// import declaration both key off it, so the two cannot drift
/// apart.
///
/// * `Args` → `yom_arguments_from_startup(L, C) -> Arguments*`; a
///   NULL result is exactly the invalid-text outcome (the runtime
///   validates the whole raw startup snapshot first, then converts).
/// * `EmptyArgs` → `yom_arguments_new(L, C) -> Arguments*`.
/// * `Append` → `yom_arguments_append(Arguments*, char*, L, C)`.
/// * `Count` → `yom_arguments_count(Arguments*) -> i64`.
/// * `At` → `yom_arguments_at(Arguments*, i64, L, C) -> char*`; NULL
///   is absence (negative or past-end index).
/// * `Get` → `yom_env_get_string(char*, char**, L, C) -> i64`: the name is
///   borrowed, `*out` receives one newly owned string on a present
///   success, and the status is `-1` present, `-2` absent (`*out`
///   cleared), or otherwise the exact nonnegative `EnvError` tag
///   (`*out` cleared).
/// * `ReadText` → `yom_fs_read_text_string(char*, char**, L, C) -> i64`:
///   the path is borrowed, `*out` receives one newly owned string
///   on success, and the status is `-1` success or otherwise the
///   exact nonnegative `FileError` tag (`*out` cleared).
/// * `WriteText` → `yom_fs_write_text_string(char*, char*, L, C) -> i64`:
///   path and text are both borrowed, there is no out parameter,
///   and the status is `-1` success or otherwise the exact
///   nonnegative `FileError` tag.
/// * `JsonParse` → `yom_json_parse_string(char*, JsonValue**, i64*, L, C)
///   -> i64`: the text is borrowed, `*out` receives a fresh owned
///   handle on success, `*out_detail` receives the byte offset for
///   error tags 0-5, and the status is `-1` success or otherwise
///   the exact nonnegative `JsonError` tag (ADR-030).
/// * `JsonSerialize` → `yom_json_serialize(JsonValue*, L, C) ->
///   char*`: the value is borrowed and a fresh owned string is
///   returned directly (allocation failure traps in the runtime).
/// * `JsonField` → `yom_json_field_string(JsonValue*, char*, JsonValue**,
///   i64*, L, C) -> i64` and `JsonAt` → `yom_json_at(JsonValue*,
///   i64, JsonValue**, i64*, L, C) -> i64`: value/key/index are
///   borrowed, `*out_present` reports presence (1/0) on the `-1`
///   success status with a fresh independent subtree in `*out`
///   only when present, and any other status is the exact
///   nonnegative `JsonError` tag; outputs are cleared otherwise.
/// * `JsonAsString` → `yom_json_as_string(JsonValue*, char**, L,
///   C) -> i64`, `JsonAsInt` → `yom_json_as_int(JsonValue*, i64*,
///   L, C) -> i64` and `JsonAsBool` → `yom_json_as_bool(JsonValue*,
///   i64*, L, C) -> i64`: the value is borrowed, the typed payload
///   lands in the out slot on the `-1` success status, and any
///   other status is the exact nonnegative `JsonError` tag.
/// * `JsonIsNull` → `yom_json_is_null(JsonValue*) -> i64`: the
///   value is borrowed and a nonzero result is JSON null.
/// * `ProcessRun` → `yom_process_run_string(const char*,
///   const YomArguments*, YomProcessOutput**) -> i32`: the
///   executable and the argument list are both borrowed, `*out`
///   receives one newly owned sealed handle on success (cleared
///   on error), and the status is `-1` success or otherwise the
///   exact nonnegative `ProcessError` tag.
/// * `ProcessRunWithLimit` → `yom_process_run_with_limit_string(const
///   char*, const YomArguments*, i64, YomProcessOutput**) -> i32`:
///   as `ProcessRun`, plus the caller's inclusive per-stream
///   byte budget `max_bytes` (no policy ceiling in codegen; the
///   runtime rejects negatives as `InvalidArgument`).
/// * `ProcessRunStreamed` → `yom_process_run_streamed_string(const char*,
///   const YomArguments*, YomProcessOutput**) -> i32`: exactly
///   the `ProcessRun` ABI and result; the runtime streams instead
///   of capturing, so the handle carries empty streams and the
///   child's termination status.
/// * `ProcessStdout`/`ProcessStderr` →
///   `yom_process_stdout(const YomProcessOutput*, L, C) -> YomBuffer*`
///   (and the `stderr` twin): the output is borrowed and a fresh
///   independent buffer owner is returned directly.
/// * `ProcessStatus` → `yom_process_status(const
///   YomProcessOutput*, i64*) -> i32`: the output is borrowed,
///   `*detail` receives the termination payload, and the result
///   is the termination tag (`0` exited, `1` signaled, in
///   `Termination` variant order).
/// * `ProcessSpawn` → `yom_process_spawn_string(const char*,
///   const YomArguments*, YomChild**) -> i32` (ADR-031): exactly
///   the `ProcessRun` ABI and result, but `*out` receives one
///   newly owned sealed `Child` handle on success (cleared on
///   error); `spawn` follows `run` per ADR-031.
/// * `ProcessPump` → `yom_process_pump(YomChild*,
///   const YomBuffer*, i64, i64, i64*) -> i32`: the child handle
///   value is passed for the `mut` operation (never its slot),
///   the input buffer is borrowed, `*out` receives the accepted
///   byte count from `offset` on the `-1` success status
///   (cleared on error), and any other result is the exact
///   nonnegative `ProcessError` tag.
/// * `ProcessStdoutChunk`/`ProcessStderrChunk` →
///   `yom_process_stdout_chunk(const YomChild*, i64, i64) ->
///   YomBuffer*` (and the `stderr` twin): the child is borrowed
///   and a fresh independent buffer copy of the latest chunk is
///   returned directly; these are the only ADR-031 operations
///   carrying an `L, C` allocation pair (the call's line/column).
/// * `ProcessCloseStdin` → `yom_process_close_stdin(YomChild*)
///   -> i32`: the `mut` child handle value, no out parameter;
///   `-1` success, otherwise the exact nonnegative
///   `ProcessError` tag.
/// * `ProcessExited`/`ProcessDone`/`ProcessStdinClosed` →
///   `yom_process_exited(const YomChild*) -> i32` (and the
///   `done`/`stdin_closed` twins): the borrowed child handle,
///   and the result is `i32` 0/1.
/// * `ProcessFinish`/`ProcessCancel` →
///   `yom_process_finish(YomChild*, i32*, i64*) -> i32` (and the
///   `cancel` twin): the `mut` child handle value, `*kind`
///   receives the termination tag (`0` exited, `1` signaled, in
///   `Termination` variant order) and `*detail` the termination
///   payload on the `-1` success status (both cleared on
///   error); any other result is the exact nonnegative
///   `ProcessError` tag.
pub(crate) const fn env_runtime_symbol(op: EnvOp) -> &'static str {
    match op {
        EnvOp::Args => "yom_arguments_from_startup",
        EnvOp::EmptyArgs => "yom_arguments_new",
        EnvOp::Append => "yom_arguments_append",
        EnvOp::Count => "yom_arguments_count",
        EnvOp::At => "yom_arguments_at",
        EnvOp::Get => "yom_env_get_string",
        EnvOp::ReadBytes => "yom_fs_read_bytes_string",
        EnvOp::WriteBytes => "yom_fs_write_bytes_string",
        EnvOp::BufferStore => "yom_buffer_store",
        EnvOp::BufferReserve => "yom_buffer_reserve_additional",
        EnvOp::BufferAppendRange => "yom_buffer_append_range",
        EnvOp::BufferCopyWithin => "yom_buffer_copy_within",
        EnvOp::ReadText => "yom_fs_read_text_string",
        EnvOp::WriteText => "yom_fs_write_text_string",
        EnvOp::JsonParse => "yom_json_parse_string",
        EnvOp::JsonSerialize => "yom_json_serialize",
        EnvOp::JsonField => "yom_json_field_string",
        EnvOp::JsonAt => "yom_json_at",
        EnvOp::JsonAsString => "yom_json_as_string",
        EnvOp::JsonAsInt => "yom_json_as_int",
        EnvOp::JsonAsBool => "yom_json_as_bool",
        EnvOp::JsonIsNull => "yom_json_is_null",
        EnvOp::ProcessRun => "yom_process_run_string",
        EnvOp::ProcessRunWithLimit => "yom_process_run_with_limit_string",
        EnvOp::ProcessRunStreamed => "yom_process_run_streamed_string",
        EnvOp::ProcessStdout => "yom_process_stdout",
        EnvOp::ProcessStderr => "yom_process_stderr",
        EnvOp::ProcessStatus => "yom_process_status",
        EnvOp::ProcessSpawn => "yom_process_spawn_string",
        EnvOp::ProcessPump => "yom_process_pump",
        EnvOp::ProcessStdoutChunk => "yom_process_stdout_chunk",
        EnvOp::ProcessStderrChunk => "yom_process_stderr_chunk",
        EnvOp::ProcessCloseStdin => "yom_process_close_stdin",
        EnvOp::ProcessExited => "yom_process_exited",
        EnvOp::ProcessDone => "yom_process_done",
        EnvOp::ProcessFinish => "yom_process_finish",
        EnvOp::ProcessCancel => "yom_process_cancel",
        EnvOp::ProcessStdinClosed => "yom_process_stdin_closed",
    }
}

/// Returns the machine parameter types of [`env_runtime_symbol`] on
/// `target`: sealed `Arguments` handles, owned and borrowed
/// `string` handles and the `char **` out slot cross as the
/// target's pointer type, while the index and the `L, C`
/// allocation-trap location pair are plain `i64` (ADR-029).
/// `Get`/`ReadText` take `(borrowed, out, L, C)` and `WriteText`
/// takes `(borrowed path, borrowed text, L, C)`: the same machine
/// shape with different pointer meanings, distinguished only by
/// the symbol table above. The process operations (P5.14)
/// split the `L, C` pattern: `ProcessRun`/`ProcessRunStreamed`
/// take `(borrowed executable, borrowed args, out)`,
/// `ProcessRunWithLimit` inserts the plain-`i64` budget before
/// the out slot, `ProcessStatus` takes `(borrowed output,
/// detail)`, and only the two stream copies carry an `L, C`
/// pair after the borrowed output. ADR-031 child operations
/// take the child handle *value* as the target pointer type in
/// every position (including the `mut` operations `pump`,
/// `close_stdin`, `finish` and `cancel`: never a pointer to the
/// caller's local slot); `spawn` takes `(borrowed executable,
/// borrowed args, out)` like the `run` family, `pump`
/// takes `(child, borrowed input, plain-i64 offset, plain-i64
/// timeout_ms, i64* out)`, the chunk copies take `(borrowed
/// child, L, C)`, the predicates and `close_stdin` take the
/// single child pointer, and `finish`/`cancel` take `(child,
/// i32* kind, i64* detail)` with both out slots pointer-typed.
pub(crate) fn env_runtime_params(
    target: Target,
    op: EnvOp,
) -> Result<Vec<MachineType>, CodegenError> {
    let pointer = pointer_machine_type(target).ok_or_else(|| {
        CodegenError::Unsupported(format!(
            "env operation `{}` has no pointer machine type on target `{}`",
            env_runtime_symbol(op),
            target.triple()
        ))
    })?;
    Ok(match op {
        EnvOp::Args | EnvOp::EmptyArgs => vec![types::I64, types::I64],
        EnvOp::ReadBytes => vec![pointer, types::I64, pointer, types::I64, types::I64],
        EnvOp::WriteBytes => vec![pointer, pointer, types::I64, types::I64],
        EnvOp::BufferStore => vec![pointer, types::I64, types::I64, types::I64, types::I64],
        EnvOp::BufferReserve => vec![pointer, types::I64, types::I64, types::I64],
        EnvOp::BufferAppendRange => vec![
            pointer,
            pointer,
            types::I64,
            types::I64,
            types::I64,
            types::I64,
        ],
        EnvOp::BufferCopyWithin => vec![
            pointer,
            types::I64,
            types::I64,
            types::I64,
            types::I64,
            types::I64,
        ],
        EnvOp::Append => vec![pointer, pointer, types::I64, types::I64],
        EnvOp::Count => vec![pointer],
        EnvOp::At => vec![pointer, types::I64, types::I64, types::I64],
        EnvOp::Get | EnvOp::ReadText | EnvOp::WriteText => {
            vec![pointer, pointer, types::I64, types::I64]
        }
        // ADR-030: borrowed text/handle, `char **`/`JsonValue **`
        // and `i64 *` out slots are the target pointer type; the
        // `at` index and the `L, C` pair are plain `i64`.
        EnvOp::JsonParse => vec![pointer, pointer, pointer, types::I64, types::I64],
        EnvOp::JsonSerialize => vec![pointer, types::I64, types::I64],
        EnvOp::JsonField => {
            vec![pointer, pointer, pointer, pointer, types::I64, types::I64]
        }
        EnvOp::JsonAt => {
            vec![
                pointer,
                types::I64,
                pointer,
                pointer,
                types::I64,
                types::I64,
            ]
        }
        EnvOp::JsonAsString | EnvOp::JsonAsInt | EnvOp::JsonAsBool => {
            vec![pointer, pointer, types::I64, types::I64]
        }
        EnvOp::JsonIsNull => vec![pointer],
        // P5.14: borrowed executable/args/output, the
        // `YomProcessOutput **` out slot and the `i64 *` detail
        // slot are all the target pointer type. Stream copies take L, C.
        EnvOp::ProcessRun | EnvOp::ProcessRunStreamed => vec![pointer, pointer, pointer],
        EnvOp::ProcessRunWithLimit => vec![pointer, pointer, types::I64, pointer],
        EnvOp::ProcessStdout | EnvOp::ProcessStderr => vec![pointer, types::I64, types::I64],
        EnvOp::ProcessStatus => vec![pointer, pointer],
        // ADR-031: child handle values, borrowed buffers and
        // every out slot (`YomChild **`, `i64 *`, `i32 *`) are
        // the target pointer type; `pump`'s offset/timeout are
        // plain `i64`, and only the chunk copies carry `L, C`.
        EnvOp::ProcessSpawn => vec![pointer, pointer, pointer],
        EnvOp::ProcessPump => vec![pointer, pointer, types::I64, types::I64, pointer],
        EnvOp::ProcessStdoutChunk | EnvOp::ProcessStderrChunk => {
            vec![pointer, types::I64, types::I64]
        }
        EnvOp::ProcessCloseStdin
        | EnvOp::ProcessExited
        | EnvOp::ProcessDone
        | EnvOp::ProcessStdinClosed => vec![pointer],
        EnvOp::ProcessFinish | EnvOp::ProcessCancel => vec![pointer, pointer, pointer],
    })
}

/// Returns the machine return type of [`env_runtime_symbol`] on
/// `target`: a pointer handle for `Args`/`EmptyArgs`/`At`, the
/// fresh serialized string for `JsonSerialize` and the fresh
/// captured buffers for `ProcessStdout`/`ProcessStderr`, the
/// `i64` entry count for `Count`, the `i64` private status
/// (`-1`/`-2`/nonnegative error tag) for `Get`/`ReadText`/
/// `WriteText` and the fallible JSON operations, an `i64`
/// null truth value for `JsonIsNull`, the `i32` private status
/// (`-1` success, otherwise the nonnegative `ProcessError` tag)
/// for `ProcessRun`/`ProcessRunWithLimit`/`ProcessRunStreamed`
/// and the `i32` termination tag for `ProcessStatus`, and no
/// result for the in-place `Append`. ADR-031: the fresh chunk
/// buffers cross as pointer handles (`ProcessStdoutChunk`/
/// `ProcessStderrChunk`), while `ProcessSpawn`/`ProcessPump`/
/// `ProcessCloseStdin`/`ProcessFinish`/`ProcessCancel` return
/// the `i32` private status and the three predicates
/// (`ProcessExited`/`ProcessDone`/`ProcessStdinClosed`) return
/// the `i32` 0/1 truth value — never an `i64`.
pub(crate) fn env_runtime_return(
    target: Target,
    op: EnvOp,
) -> Result<Option<MachineType>, CodegenError> {
    let pointer = pointer_machine_type(target).ok_or_else(|| {
        CodegenError::Unsupported(format!(
            "env operation `{}` has no pointer machine type on target `{}`",
            env_runtime_symbol(op),
            target.triple()
        ))
    })?;
    Ok(match op {
        EnvOp::Args | EnvOp::EmptyArgs | EnvOp::At | EnvOp::JsonSerialize => Some(pointer),
        EnvOp::Count
        | EnvOp::Get
        | EnvOp::ReadText
        | EnvOp::WriteText
        | EnvOp::JsonParse
        | EnvOp::JsonField
        | EnvOp::JsonAt
        | EnvOp::JsonAsString
        | EnvOp::JsonAsInt
        | EnvOp::JsonAsBool
        | EnvOp::JsonIsNull => Some(types::I64),
        // P5.14: the fresh captured buffers cross as pointer handles.
        EnvOp::ProcessStdout | EnvOp::ProcessStderr => Some(pointer),
        // P5.14: C `int32_t` status/termination tag, not the `i64`
        // private status of the other OS/JSON adapters.
        EnvOp::ProcessRun
        | EnvOp::ProcessRunWithLimit
        | EnvOp::ProcessRunStreamed
        | EnvOp::ProcessStatus => Some(types::I32),
        // ADR-031: fresh chunk buffers are pointer handles.
        EnvOp::ProcessStdoutChunk | EnvOp::ProcessStderrChunk => Some(pointer),
        // ADR-031: C `int32_t` private status for the fallible
        // child operations and `i32` 0/1 for the predicates.
        EnvOp::ProcessSpawn
        | EnvOp::ProcessPump
        | EnvOp::ProcessCloseStdin
        | EnvOp::ProcessExited
        | EnvOp::ProcessDone
        | EnvOp::ProcessFinish
        | EnvOp::ProcessCancel
        | EnvOp::ProcessStdinClosed => Some(types::I32),
        EnvOp::ReadBytes => Some(types::I64),
        EnvOp::WriteBytes => Some(types::I64),
        EnvOp::BufferStore => None,
        EnvOp::BufferReserve => None,
        EnvOp::BufferAppendRange => None,
        EnvOp::BufferCopyWithin => None,
        EnvOp::Append => None,
    })
}

/// Declares the runtime import for one trusted environment operation
/// through the single [`env_runtime_symbol`] /
/// [`env_runtime_params`] / [`env_runtime_return`] table, so the
/// declared C signature is the emitted signature by construction.
fn declare_env_import(
    module: &mut ObjectModule,
    target: Target,
    op: EnvOp,
) -> Result<FuncId, CodegenError> {
    let params = env_runtime_params(target, op)?;
    let returns = env_runtime_return(target, op)?;
    declare_import(module, target, env_runtime_symbol(op), &params, returns)
}

/// Validates a verified env call's shape against the one descriptor
/// table in `yom-types` (ADR-029 argument checkpoint): the operand
/// count and destination presence must match
/// `op.signature(span)`, and that signature's parameter modes must be
/// exactly `op.modes()` — codegen keeps no independent mode list.
/// Returns the signature for the caller's further checks. A mismatch
/// is an internal [`CodegenError::Unsupported`] (the verifier is
/// responsible for rejecting forged MIR earlier with `E9000`); no
/// object is produced for such a call.
pub(crate) fn validate_env_call(
    op: EnvOp,
    span: SourceSpan,
    args_len: usize,
    has_dest: bool,
) -> Result<ExternalFunctionInfo, CodegenError> {
    let symbol = env_runtime_symbol(op);
    let modes = op.modes();
    let signature = op.signature(span);
    if signature.param_modes.as_slice() != modes {
        return Err(CodegenError::Unsupported(format!(
            "env operation `{symbol}` signature modes do not match its descriptor modes"
        )));
    }
    if signature.params.len() != modes.len() || signature.param_names.len() != modes.len() {
        return Err(CodegenError::Unsupported(format!(
            "env operation `{symbol}` signature is not parallel to its descriptor modes"
        )));
    }
    if args_len != modes.len() {
        return Err(CodegenError::Unsupported(format!(
            "env operation `{symbol}` expects {} argument(s), found {args_len}",
            modes.len()
        )));
    }
    let returns_value = !matches!(
        signature.return_type,
        CanonicalType::Primitive(Primitive::Void)
    );
    if returns_value != has_dest {
        return Err(CodegenError::Unsupported(format!(
            "env operation `{symbol}` {} a destination",
            if returns_value {
                "requires"
            } else {
                "must not have"
            }
        )));
    }
    Ok(signature)
}

impl RuntimeSymbols {
    /// Declares the minimal runtime and libc helper imports.
    pub(crate) fn declare(module: &mut ObjectModule, target: Target) -> Result<Self, CodegenError> {
        let pointer = pointer_machine_type(target).ok_or_else(|| {
            CodegenError::Unsupported(format!(
                "yom_child_drop has no pointer machine type on target `{}`",
                target.triple()
            ))
        })?;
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
            print_string: declare_import(module, target, "yom_print_string", &[types::I64], None)?,
            string_different: declare_import(
                module,
                target,
                "yom_string_different",
                &[types::I64, types::I64],
                Some(types::I32),
            )?,
            string_compare: declare_import(
                module,
                target,
                "yom_string_compare",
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
            string_clone: declare_import(
                module,
                target,
                "yom_string_clone",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            hash_int: declare_import(
                module,
                target,
                "yom_hash_int",
                &[types::I64],
                Some(types::I64),
            )?,
            hash_string: declare_import(
                module,
                target,
                "yom_hash_string",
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
            uint_to_string: declare_import(
                module,
                target,
                "yom_uint_to_string",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            bool_to_string: declare_import(
                module,
                target,
                "yom_bool_to_string",
                &[types::I64, types::I64, types::I64],
                Some(types::I64),
            )?,
            f64_to_string: declare_import(
                module,
                target,
                "yom_f64_to_string",
                &[types::F64, types::I64, types::I64],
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
            buffer_data: declare_import(
                module,
                target,
                "yom_buffer_data",
                &[types::I64],
                Some(types::I64),
            )?,
            foreign_copy: declare_import(
                module,
                target,
                "yom_foreign_copy",
                &[types::I64; 6],
                Some(types::I64),
            )?,
            buffer_len: declare_import(
                module,
                target,
                "yom_buffer_len",
                &[types::I64],
                Some(types::I64),
            )?,
            list_new: declare_import(
                module,
                target,
                "yom_list_new",
                &[types::I64, types::I64],
                Some(types::I64),
            )?,
            list_len: declare_import(
                module,
                target,
                "yom_list_len",
                &[types::I64],
                Some(types::I64),
            )?,
            list_push: declare_import(module, target, "yom_list_push", &[types::I64; 9], None)?,
            list_pop: declare_import(
                module,
                target,
                "yom_list_pop",
                &[types::I64; 3],
                Some(types::I64),
            )?,
            list_remove_at: declare_import(
                module,
                target,
                "yom_list_remove_at",
                &[types::I64; 4],
                Some(types::I64),
            )?,
            list_insert: declare_import(
                module,
                target,
                "yom_list_insert",
                &[types::I64; 10],
                Some(types::I64),
            )?,
            list_get_copy: declare_import(
                module,
                target,
                "yom_list_get_copy",
                &[types::I64; 8],
                Some(types::I64),
            )?,
            list_set_copy: declare_import(
                module,
                target,
                "yom_list_set_copy",
                &[types::I64; 8],
                Some(types::I64),
            )?,
            list_contains: declare_import(
                module,
                target,
                "yom_list_contains",
                &[types::I64; 4],
                Some(types::I64),
            )?,
            list_clear: declare_import(module, target, "yom_list_clear", &[types::I64; 5], None)?,
            array_iter_next: declare_import(
                module,
                target,
                "yom_array_iter_next",
                &[types::I64; 9],
                Some(types::I64),
            )?,
            list_iter_next: declare_import(
                module,
                target,
                "yom_list_iter_next",
                &[types::I64; 8],
                Some(types::I64),
            )?,
            map_iter_next: declare_import(
                module,
                target,
                "yom_map_iter_next",
                &[types::I64; 13],
                Some(types::I64),
            )?,
            set_iter_next: declare_import(
                module,
                target,
                "yom_set_iter_next",
                &[types::I64; 9],
                Some(types::I64),
            )?,
            array_write_back: declare_import(
                module,
                target,
                "yom_array_write_back",
                &[types::I64; 7],
                None,
            )?,
            list_write_back: declare_import(
                module,
                target,
                "yom_list_write_back",
                &[types::I64; 6],
                None,
            )?,
            map_new: declare_import(
                module,
                target,
                "yom_map_new",
                &[types::I64; 2],
                Some(types::I64),
            )?,
            map_len: declare_import(
                module,
                target,
                "yom_map_len",
                &[types::I64],
                Some(types::I64),
            )?,
            map_insert: declare_import(
                module,
                target,
                "yom_map_insert",
                &[types::I64; 18],
                Some(types::I64),
            )?,
            map_remove: declare_import(
                module,
                target,
                "yom_map_remove",
                &[types::I64; 16],
                Some(types::I64),
            )?,
            map_contains_key: declare_import(
                module,
                target,
                "yom_map_contains_key",
                &[types::I64; 8],
                Some(types::I64),
            )?,
            map_get_copy: declare_import(
                module,
                target,
                "yom_map_get_copy",
                &[types::I64; 13],
                Some(types::I64),
            )?,
            map_clear: declare_import(module, target, "yom_map_clear", &[types::I64; 9], None)?,
            set_new: declare_import(
                module,
                target,
                "yom_set_new",
                &[types::I64; 2],
                Some(types::I64),
            )?,
            set_len: declare_import(
                module,
                target,
                "yom_set_len",
                &[types::I64],
                Some(types::I64),
            )?,
            set_insert: declare_import(
                module,
                target,
                "yom_set_insert",
                &[types::I64; 11],
                Some(types::I64),
            )?,
            set_remove: declare_import(
                module,
                target,
                "yom_set_remove",
                &[types::I64; 12],
                Some(types::I64),
            )?,
            set_contains: declare_import(
                module,
                target,
                "yom_set_contains",
                &[types::I64; 8],
                Some(types::I64),
            )?,
            set_clear: declare_import(module, target, "yom_set_clear", &[types::I64; 5], None)?,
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
            // ADR-029 argument checkpoint: declared through the one
            // `EnvOp` ABI table above (symbol, parameter and return
            // machine types), under the selected target's C calling
            // convention like every other runtime import.
            arguments_from_startup: declare_env_import(module, target, EnvOp::Args)?,
            arguments_new: declare_env_import(module, target, EnvOp::EmptyArgs)?,
            arguments_append: declare_env_import(module, target, EnvOp::Append)?,
            arguments_count: declare_env_import(module, target, EnvOp::Count)?,
            arguments_at: declare_env_import(module, target, EnvOp::At)?,
            env_get: declare_env_import(module, target, EnvOp::Get)?,
            fs_read_bytes: declare_env_import(module, target, EnvOp::ReadBytes)?,
            fs_write_bytes: declare_env_import(module, target, EnvOp::WriteBytes)?,
            buffer_store: declare_env_import(module, target, EnvOp::BufferStore)?,
            buffer_reserve: declare_env_import(module, target, EnvOp::BufferReserve)?,
            buffer_append_range: declare_env_import(module, target, EnvOp::BufferAppendRange)?,
            buffer_copy_within: declare_env_import(module, target, EnvOp::BufferCopyWithin)?,
            fs_read_text: declare_env_import(module, target, EnvOp::ReadText)?,
            fs_write_text: declare_env_import(module, target, EnvOp::WriteText)?,
            // ADR-030: declared through the one `EnvOp` ABI table
            // above, under the selected target's C calling
            // convention like every other runtime import.
            json_parse: declare_env_import(module, target, EnvOp::JsonParse)?,
            json_serialize: declare_env_import(module, target, EnvOp::JsonSerialize)?,
            json_field: declare_env_import(module, target, EnvOp::JsonField)?,
            json_at: declare_env_import(module, target, EnvOp::JsonAt)?,
            json_as_string: declare_env_import(module, target, EnvOp::JsonAsString)?,
            json_as_int: declare_env_import(module, target, EnvOp::JsonAsInt)?,
            json_as_bool: declare_env_import(module, target, EnvOp::JsonAsBool)?,
            json_is_null: declare_env_import(module, target, EnvOp::JsonIsNull)?,
            // P5.14: declared through the one `EnvOp` ABI table
            // above (`i32` status/tag returns, pointer buffer
            // returns; only the stream copies carry an `L, C`
            // pair), under the selected target's C calling
            // convention like every other runtime import.
            process_run: declare_env_import(module, target, EnvOp::ProcessRun)?,
            process_run_with_limit: declare_env_import(module, target, EnvOp::ProcessRunWithLimit)?,
            process_run_streamed: declare_env_import(module, target, EnvOp::ProcessRunStreamed)?,
            process_stdout: declare_env_import(module, target, EnvOp::ProcessStdout)?,
            process_stderr: declare_env_import(module, target, EnvOp::ProcessStderr)?,
            process_status: declare_env_import(module, target, EnvOp::ProcessStatus)?,
            // ADR-031: declared through the one `EnvOp` ABI table
            // above (`i32` status/truth returns, pointer chunk
            // returns; only the chunk copies carry an `L, C`
            // pair), under the selected target's C calling
            // convention like every other runtime import.
            process_spawn: declare_env_import(module, target, EnvOp::ProcessSpawn)?,
            process_pump: declare_env_import(module, target, EnvOp::ProcessPump)?,
            process_stdout_chunk: declare_env_import(module, target, EnvOp::ProcessStdoutChunk)?,
            process_stderr_chunk: declare_env_import(module, target, EnvOp::ProcessStderrChunk)?,
            process_close_stdin: declare_env_import(module, target, EnvOp::ProcessCloseStdin)?,
            process_exited: declare_env_import(module, target, EnvOp::ProcessExited)?,
            process_done: declare_env_import(module, target, EnvOp::ProcessDone)?,
            process_finish: declare_env_import(module, target, EnvOp::ProcessFinish)?,
            process_cancel: declare_env_import(module, target, EnvOp::ProcessCancel)?,
            process_stdin_closed: declare_env_import(module, target, EnvOp::ProcessStdinClosed)?,
            // ADR-031: `void yom_child_drop(YomChild *)` through
            // the selected target's pointer type and C calling
            // convention; declared directly (not an `EnvOp`) so
            // direct `Child` drops reach the destructor without
            // a descriptor round-trip.
            child_drop: declare_import(module, target, "yom_child_drop", &[pointer], None)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::ir::types;
    use yom_source::{SourceId, SourceSpan};
    use yom_types::{EnvOp, Primitive};

    use super::{
        CodegenError, Target, env_runtime_params, env_runtime_return, env_runtime_symbol,
        pointer_machine_type, validate_env_call,
    };

    fn span() -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), 0, 0).expect("span")
    }

    #[test]
    fn env_runtime_symbols_are_the_reviewed_os_helpers() {
        // ADR-029: `Args` is the new startup decode; the other four
        // argument operations are the sealed-storage helpers, and
        // `Get`/`ReadText`/`WriteText` are the production OS
        // adapters (P5.11/P5.13). ADR-030 adds the eight production
        // JSON operations (P5.15), P5.14 adds the six production
        // process operations, and ADR-031 adds the ten interactive
        // child operations. `EnvOp::ALL` holds exactly these
        // thirty-two operations, no two share a symbol, and no
        // symbol is a pre-existing unrelated helper. The ADR-031
        // destructor `yom_child_drop` is deliberately absent: it
        // is not an `EnvOp` and has no clone counterpart.
        let cases = [
            (EnvOp::Args, "yom_arguments_from_startup"),
            (EnvOp::EmptyArgs, "yom_arguments_new"),
            (EnvOp::Append, "yom_arguments_append"),
            (EnvOp::Count, "yom_arguments_count"),
            (EnvOp::At, "yom_arguments_at"),
            (EnvOp::Get, "yom_env_get_string"),
            (EnvOp::ReadBytes, "yom_fs_read_bytes_string"),
            (EnvOp::WriteBytes, "yom_fs_write_bytes_string"),
            (EnvOp::BufferStore, "yom_buffer_store"),
            (EnvOp::BufferReserve, "yom_buffer_reserve_additional"),
            (EnvOp::BufferAppendRange, "yom_buffer_append_range"),
            (EnvOp::BufferCopyWithin, "yom_buffer_copy_within"),
            (EnvOp::ReadText, "yom_fs_read_text_string"),
            (EnvOp::WriteText, "yom_fs_write_text_string"),
            (EnvOp::JsonParse, "yom_json_parse_string"),
            (EnvOp::JsonSerialize, "yom_json_serialize"),
            (EnvOp::JsonField, "yom_json_field_string"),
            (EnvOp::JsonAt, "yom_json_at"),
            (EnvOp::JsonAsString, "yom_json_as_string"),
            (EnvOp::JsonAsInt, "yom_json_as_int"),
            (EnvOp::JsonAsBool, "yom_json_as_bool"),
            (EnvOp::JsonIsNull, "yom_json_is_null"),
            (EnvOp::ProcessRun, "yom_process_run_string"),
            (
                EnvOp::ProcessRunWithLimit,
                "yom_process_run_with_limit_string",
            ),
            (EnvOp::ProcessRunStreamed, "yom_process_run_streamed_string"),
            (EnvOp::ProcessStdout, "yom_process_stdout"),
            (EnvOp::ProcessStderr, "yom_process_stderr"),
            (EnvOp::ProcessStatus, "yom_process_status"),
            (EnvOp::ProcessSpawn, "yom_process_spawn_string"),
            (EnvOp::ProcessPump, "yom_process_pump"),
            (EnvOp::ProcessStdoutChunk, "yom_process_stdout_chunk"),
            (EnvOp::ProcessStderrChunk, "yom_process_stderr_chunk"),
            (EnvOp::ProcessCloseStdin, "yom_process_close_stdin"),
            (EnvOp::ProcessExited, "yom_process_exited"),
            (EnvOp::ProcessDone, "yom_process_done"),
            (EnvOp::ProcessFinish, "yom_process_finish"),
            (EnvOp::ProcessCancel, "yom_process_cancel"),
            (EnvOp::ProcessStdinClosed, "yom_process_stdin_closed"),
        ];
        assert_eq!(EnvOp::ALL.len(), cases.len());
        let mut symbols = std::collections::HashSet::new();
        for (op, symbol) in cases {
            assert!(EnvOp::ALL.contains(&op), "{op:?} is in EnvOp::ALL");
            assert_eq!(env_runtime_symbol(op), symbol);
            assert!(symbols.insert(symbol), "{symbol} is unique");
        }
    }

    #[test]
    fn env_runtime_abi_follows_pointer_and_location_conventions() {
        // Both described targets are 8-byte pointer targets, so every
        // handle parameter/return is the target pointer type; `L, C`
        // and the `At` index are `i64`; `Count` and the three
        // production adapters return `i64` (the count and the private
        // status respectively); and `Append` returns nothing. `Get`
        // and `ReadText` take `(borrowed, out, L, C)`; `WriteText`
        // takes `(borrowed path, borrowed text, L, C)` — the same
        // machine shape with different pointer meanings. The
        // process operations (below in the table) return `i32`
        // (`run`/`status`) or a fresh buffer pointer (the stream
        // reads) and carry no `L, C` pair; ADR-031 splits that
        // pattern (only the chunk copies carry `L, C`, and the
        // predicates return plain `i32` 0/1, never `i64`).
        for target in Target::ALL {
            let pointer = pointer_machine_type(target).expect("pointer type");
            let cases: [(EnvOp, &[cranelift_codegen::ir::Type], Option<_>); 38] = [
                (EnvOp::Args, &[types::I64, types::I64], Some(pointer)),
                (EnvOp::EmptyArgs, &[types::I64, types::I64], Some(pointer)),
                (
                    EnvOp::Append,
                    &[pointer, pointer, types::I64, types::I64],
                    None,
                ),
                (EnvOp::Count, &[pointer], Some(types::I64)),
                (
                    EnvOp::At,
                    &[pointer, types::I64, types::I64, types::I64],
                    Some(pointer),
                ),
                (
                    EnvOp::Get,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::ReadText,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::WriteText,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                // ADR-030: `parse` takes `(text, out, out_detail,
                // L, C)` and returns the `i64` status; `serialize`
                // takes `(value, L, C)` and returns the fresh
                // string pointer; `field` takes `(value, key, out,
                // out_present, L, C)` and `at` takes `(value, index,
                // out, out_present, L, C)`, both returning the `i64`
                // status; the three typed reads take `(value, out,
                // L, C)` returning the `i64` status; `is_null` takes
                // `(value)` returning the `i64` truth value.
                (
                    EnvOp::JsonParse,
                    &[pointer, pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::JsonSerialize,
                    &[pointer, types::I64, types::I64],
                    Some(pointer),
                ),
                (
                    EnvOp::JsonField,
                    &[pointer, pointer, pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::JsonAt,
                    &[
                        pointer,
                        types::I64,
                        pointer,
                        pointer,
                        types::I64,
                        types::I64,
                    ],
                    Some(types::I64),
                ),
                (
                    EnvOp::JsonAsString,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::JsonAsInt,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::JsonAsBool,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (EnvOp::JsonIsNull, &[pointer], Some(types::I64)),
                // P5.14: `run`/`run_streamed` take `(executable,
                // args, out)` and return the `i32` status;
                // `run_with_limit` inserts the plain-`i64` budget
                // before `out`; the stream reads take `(output,
                // L, C)` and return the fresh buffer pointer;
                // `status` takes `(output, detail)` and returns
                // the `i32` termination tag.
                (
                    EnvOp::ProcessRun,
                    &[pointer, pointer, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessRunWithLimit,
                    &[pointer, pointer, types::I64, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessRunStreamed,
                    &[pointer, pointer, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessStdout,
                    &[pointer, types::I64, types::I64],
                    Some(pointer),
                ),
                (
                    EnvOp::ProcessStderr,
                    &[pointer, types::I64, types::I64],
                    Some(pointer),
                ),
                (EnvOp::ProcessStatus, &[pointer, pointer], Some(types::I32)),
                // ADR-031: `spawn` follows `run` (`(executable,
                // args, out)`, `i32` status); `pump` takes
                // `(child, input, offset, timeout_ms, out)` with
                // plain-`i64` offset/timeout and the `i32` status;
                // the chunk copies take `(child, L, C)` and return
                // the fresh buffer pointer; `close_stdin` and the
                // three predicates take the single child pointer
                // and return `i32` (status / 0/1 truth);
                // `finish`/`cancel` take `(child, kind, detail)`
                // and return the `i32` status. No other ADR-031
                // operation carries an `L, C` pair.
                (
                    EnvOp::ProcessSpawn,
                    &[pointer, pointer, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessPump,
                    &[pointer, pointer, types::I64, types::I64, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessStdoutChunk,
                    &[pointer, types::I64, types::I64],
                    Some(pointer),
                ),
                (
                    EnvOp::ProcessStderrChunk,
                    &[pointer, types::I64, types::I64],
                    Some(pointer),
                ),
                (EnvOp::ProcessCloseStdin, &[pointer], Some(types::I32)),
                (EnvOp::ProcessExited, &[pointer], Some(types::I32)),
                (EnvOp::ProcessDone, &[pointer], Some(types::I32)),
                (
                    EnvOp::ProcessFinish,
                    &[pointer, pointer, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ProcessCancel,
                    &[pointer, pointer, pointer],
                    Some(types::I32),
                ),
                (
                    EnvOp::ReadBytes,
                    &[pointer, types::I64, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::WriteBytes,
                    &[pointer, pointer, types::I64, types::I64],
                    Some(types::I64),
                ),
                (
                    EnvOp::BufferStore,
                    &[pointer, types::I64, types::I64, types::I64, types::I64],
                    None,
                ),
                (
                    EnvOp::BufferReserve,
                    &[pointer, types::I64, types::I64, types::I64],
                    None,
                ),
                (
                    EnvOp::BufferAppendRange,
                    &[
                        pointer,
                        pointer,
                        types::I64,
                        types::I64,
                        types::I64,
                        types::I64,
                    ],
                    None,
                ),
                (
                    EnvOp::BufferCopyWithin,
                    &[
                        pointer,
                        types::I64,
                        types::I64,
                        types::I64,
                        types::I64,
                        types::I64,
                    ],
                    None,
                ),
                (EnvOp::ProcessStdinClosed, &[pointer], Some(types::I32)),
            ];
            for (op, params, returns) in cases {
                assert_eq!(
                    env_runtime_params(target, op).expect("params"),
                    params,
                    "{target}"
                );
                assert_eq!(
                    env_runtime_return(target, op).expect("return"),
                    returns,
                    "{target}"
                );
            }
        }
    }

    #[test]
    fn env_call_validation_accepts_each_descriptor_shape() {
        // Positive: arity and destination presence follow the one
        // `yom-types` descriptor (`op.modes()` / `op.signature(span)`)
        // for every operation in `EnvOp::ALL`, with `Append` the only
        // directly void result (`WriteText` returns a `Result`, so it
        // does take a destination).
        for op in EnvOp::ALL {
            let modes = op.modes();
            let has_dest = !matches!(op, EnvOp::Append) && !EnvOp::BYTES.contains(&op);
            let signature =
                validate_env_call(op, span(), modes.len(), has_dest).expect("shape validates");
            assert_eq!(signature.param_modes.as_slice(), modes);
            assert_eq!(signature.params.len(), modes.len());
        }
        let append = validate_env_call(EnvOp::Append, span(), 2, false).expect("append shape");
        assert_eq!(
            append.return_type,
            yom_types::CanonicalType::Primitive(Primitive::Void)
        );
        // The three production adapters are all-read string
        // operations returning a `Result` (the nested
        // `Result[Option[string], EnvError]` for `Get`, the unit-Ok
        // `Result[void, FileError]` for `WriteText`).
        let string = yom_types::CanonicalType::Primitive(Primitive::String);
        for (op, params) in [
            (EnvOp::Get, vec![string.clone()]),
            (EnvOp::ReadText, vec![string.clone()]),
            (EnvOp::WriteText, vec![string.clone(), string]),
        ] {
            let signature =
                validate_env_call(op, span(), params.len(), true).expect("adapter shape");
            assert_eq!(signature.params, params, "{op:?}");
            assert_eq!(
                signature.param_modes.as_slice(),
                op.modes(),
                "{op:?} keeps its all-read descriptor modes"
            );
            assert!(
                matches!(signature.return_type, yom_types::CanonicalType::Result(..)),
                "{op:?} returns a Result"
            );
        }
    }

    #[test]
    fn json_call_validation_uses_all_read_descriptors() {
        // Positive (ADR-030): every JSON operation is all-read
        // (`parse` one text, `serialize`/`as_*`/`is_null` one
        // value, `field` value+key, `at` value+index) and every
        // one takes a destination (`string` for `serialize`,
        // `bool` for `is_null`, a `Result` for the rest). The
        // exact canonical result shapes are resolved from the
        // verified MIR shells at emission time, so this test pins
        // only the descriptor modes, arity and destination
        // presence that codegen itself consumes.
        let cases: [(EnvOp, usize); 8] = [
            (EnvOp::JsonParse, 1),
            (EnvOp::JsonSerialize, 1),
            (EnvOp::JsonField, 2),
            (EnvOp::JsonAt, 2),
            (EnvOp::JsonAsString, 1),
            (EnvOp::JsonAsInt, 1),
            (EnvOp::JsonAsBool, 1),
            (EnvOp::JsonIsNull, 1),
        ];
        for (op, arity) in cases {
            // `Read` is the only mode with an empty source
            // modifier that is not exclusive (`Mut`/`MutReceiver`
            // spell `mut `, `Take` spells `take `).
            assert!(
                op.modes()
                    .iter()
                    .all(|mode| mode.modifier().is_empty() && !mode.is_exclusive()),
                "{op:?} is all-read"
            );
            assert_eq!(op.modes().len(), arity, "{op:?}");
            let signature =
                validate_env_call(op, span(), arity, true).expect("json shape validates");
            assert_eq!(signature.params.len(), arity, "{op:?}");
            assert_eq!(signature.param_names.len(), arity, "{op:?}");
            // Negative: no JSON operation is destination-less.
            let error = validate_env_call(op, span(), arity, false)
                .expect_err("destination-less json call must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(
                error.to_string().contains(env_runtime_symbol(op)),
                "{error}"
            );
        }
    }

    #[test]
    fn process_call_validation_uses_all_read_descriptors() {
        // Positive (P5.14): every process operation is all-read
        // (the `run` family reads the executable string, the
        // argument list and, for `run_with_limit`, the `int`
        // budget; the three observations read one
        // `ProcessOutput`) and every one takes a destination (a
        // `Result[ProcessOutput, ProcessError]` for the whole
        // run family, a fresh `buffer` for the stream reads, a
        // `Termination` for `status`). Negative: no process
        // operation is destination-less.
        let string = yom_types::CanonicalType::Primitive(Primitive::String);
        let run_result = yom_types::CanonicalType::Result(
            Box::new(yom_types::CanonicalType::ProcessOutput),
            Box::new(yom_types::CanonicalType::Os(
                yom_types::OsEnum::ProcessError,
            )),
        );
        let cases: [(EnvOp, Vec<_>, yom_types::CanonicalType); 6] = [
            (
                EnvOp::ProcessRun,
                vec![string.clone(), yom_types::CanonicalType::Arguments],
                run_result.clone(),
            ),
            (
                EnvOp::ProcessRunWithLimit,
                vec![
                    string.clone(),
                    yom_types::CanonicalType::Arguments,
                    yom_types::CanonicalType::Primitive(Primitive::Int),
                ],
                run_result.clone(),
            ),
            (
                EnvOp::ProcessRunStreamed,
                vec![string, yom_types::CanonicalType::Arguments],
                run_result,
            ),
            (
                EnvOp::ProcessStdout,
                vec![yom_types::CanonicalType::ProcessOutput],
                yom_types::CanonicalType::Primitive(Primitive::Buffer),
            ),
            (
                EnvOp::ProcessStderr,
                vec![yom_types::CanonicalType::ProcessOutput],
                yom_types::CanonicalType::Primitive(Primitive::Buffer),
            ),
            (
                EnvOp::ProcessStatus,
                vec![yom_types::CanonicalType::ProcessOutput],
                yom_types::CanonicalType::Os(yom_types::OsEnum::Termination),
            ),
        ];
        for (op, params, returns) in cases {
            // `Read` is the only mode with an empty source
            // modifier that is not exclusive (`Mut`/`MutReceiver`
            // spell `mut `, `Take` spells `take `).
            assert!(
                op.modes()
                    .iter()
                    .all(|mode| mode.modifier().is_empty() && !mode.is_exclusive()),
                "{op:?} is all-read"
            );
            assert_eq!(op.modes().len(), params.len(), "{op:?}");
            let signature =
                validate_env_call(op, span(), params.len(), true).expect("process shape");
            assert_eq!(signature.params, params, "{op:?}");
            assert_eq!(signature.return_type, returns, "{op:?}");
            assert_eq!(signature.param_modes.as_slice(), op.modes(), "{op:?}");
            let error = validate_env_call(op, span(), params.len(), false)
                .expect_err("destination-less process call must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(
                error.to_string().contains(env_runtime_symbol(op)),
                "{error}"
            );
        }
    }

    #[test]
    fn child_process_call_validation_uses_mut_child_descriptors() {
        // Positive (ADR-031): `spawn` reads the executable and
        // arguments; `pump` mutates the child and reads the input
        // buffer, offset and timeout; the chunk copies and the
        // three predicates read one `Child`; `close_stdin`,
        // `finish` and `cancel` mutate the child. Every operation
        // takes a destination (a `Result[Child, ProcessError]`
        // for `spawn`, `Result[int, ProcessError]` for `pump`,
        // a fresh `buffer` for the chunks, a `bool` for the
        // predicates, `Result[void, ProcessError]` for
        // `close_stdin`, and `Result[Termination, ProcessError]`
        // for `finish`/`cancel`). Negative: no child operation
        // is destination-less, so `close_stdin`'s unit `Ok` must
        // not be mistaken for a destination-less `Append`.
        let child = yom_types::CanonicalType::Child;
        let int = yom_types::CanonicalType::Primitive(Primitive::Int);
        let process_error = yom_types::CanonicalType::Os(yom_types::OsEnum::ProcessError);
        let result = |ok: yom_types::CanonicalType| {
            yom_types::CanonicalType::Result(Box::new(ok), Box::new(process_error.clone()))
        };
        let cases: [(EnvOp, Vec<_>, yom_types::CanonicalType, bool); 10] = [
            (
                EnvOp::ProcessSpawn,
                vec![
                    yom_types::CanonicalType::Primitive(Primitive::String),
                    yom_types::CanonicalType::Arguments,
                ],
                result(child.clone()),
                false,
            ),
            (
                EnvOp::ProcessPump,
                vec![
                    child.clone(),
                    yom_types::CanonicalType::Primitive(Primitive::Buffer),
                    int.clone(),
                    int.clone(),
                ],
                result(int.clone()),
                true,
            ),
            (
                EnvOp::ProcessStdoutChunk,
                vec![child.clone()],
                yom_types::CanonicalType::Primitive(Primitive::Buffer),
                false,
            ),
            (
                EnvOp::ProcessStderrChunk,
                vec![child.clone()],
                yom_types::CanonicalType::Primitive(Primitive::Buffer),
                false,
            ),
            (
                EnvOp::ProcessCloseStdin,
                vec![child.clone()],
                result(yom_types::CanonicalType::Primitive(Primitive::Void)),
                true,
            ),
            (
                EnvOp::ProcessExited,
                vec![child.clone()],
                yom_types::CanonicalType::Primitive(Primitive::Bool),
                false,
            ),
            (
                EnvOp::ProcessDone,
                vec![child.clone()],
                yom_types::CanonicalType::Primitive(Primitive::Bool),
                false,
            ),
            (
                EnvOp::ProcessFinish,
                vec![child.clone()],
                result(yom_types::CanonicalType::Os(yom_types::OsEnum::Termination)),
                true,
            ),
            (
                EnvOp::ProcessCancel,
                vec![child.clone()],
                result(yom_types::CanonicalType::Os(yom_types::OsEnum::Termination)),
                true,
            ),
            (
                EnvOp::ProcessStdinClosed,
                vec![child],
                yom_types::CanonicalType::Primitive(Primitive::Bool),
                false,
            ),
        ];
        for (op, params, returns, child_is_mut) in cases {
            let signature = validate_env_call(op, span(), params.len(), true).expect("child shape");
            assert_eq!(signature.params, params, "{op:?}");
            assert_eq!(signature.return_type, returns, "{op:?}");
            assert_eq!(signature.param_modes.as_slice(), op.modes(), "{op:?}");
            assert_eq!(op.modes().len(), params.len(), "{op:?}");
            if child_is_mut {
                // `Mut` (and any exclusive spelling) is `mut ` for
                // the child; every other parameter stays read.
                assert_eq!(op.modes()[0].modifier(), "mut ", "{op:?}");
                assert!(op.modes()[0].is_exclusive(), "{op:?}");
                assert!(
                    op.modes()[1..]
                        .iter()
                        .all(|mode| mode.modifier().is_empty() && !mode.is_exclusive()),
                    "{op:?} non-child parameters are read"
                );
            } else {
                assert!(
                    op.modes()
                        .iter()
                        .all(|mode| mode.modifier().is_empty() && !mode.is_exclusive()),
                    "{op:?} is all-read"
                );
            }
            let error = validate_env_call(op, span(), params.len(), false)
                .expect_err("destination-less child call must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(
                error.to_string().contains(env_runtime_symbol(op)),
                "{error}"
            );
        }
    }

    #[test]
    fn env_call_validation_rejects_wrong_arity_and_destination() {
        // Negative: each operation off by one operand, and every
        // operation with inverted destination presence, is an
        // internal unsupported error naming the runtime helper (no
        // object can be produced from such a call).
        for op in EnvOp::ALL {
            let modes = op.modes();
            let has_dest = !matches!(op, EnvOp::Append) && !EnvOp::BYTES.contains(&op);
            let symbol = env_runtime_symbol(op);
            for bad_len in [Some(modes.len() + 1), modes.len().checked_sub(1)]
                .into_iter()
                .flatten()
            {
                let error = validate_env_call(op, span(), bad_len, has_dest)
                    .expect_err("wrong arity must be rejected");
                assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
                assert!(error.to_string().contains(symbol), "{error}");
            }
            let error = validate_env_call(op, span(), modes.len(), !has_dest)
                .expect_err("wrong destination presence must be rejected");
            assert!(matches!(error, CodegenError::Unsupported(_)), "{error}");
            assert!(error.to_string().contains(symbol), "{error}");
        }
    }
}
