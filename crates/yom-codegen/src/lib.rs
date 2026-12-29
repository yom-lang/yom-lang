//! Native code generation for Yom using pinned Cranelift.
//!
//! Codegen accepts only the opaque [`VerifiedMir`] token
//! and emits a host-native relocatable object: ELF for
//! `x86_64-unknown-linux-gnu`, COFF for `x86_64-pc-windows-msvc`. It never
//! accepts raw MIR and performs no linking; `yom-driver` links the object
//! with the minimal runtime archive. Target facts (layout, calling
//! convention, object format and file naming) live in the [`target`]
//! module. Emission is host-only (ADR-026): [`Target::host`] selects the
//! compiling host's target and [`emit_object_for_target`] requires
//! `Target::host() == Some(selected)` through
//! [`Target::native_emission_supported`] before asking Cranelift for an
//! ISA, so a foreign descriptor produces no artifact — on either host,
//! and on an unsupported host for every descriptor. The finished ISA's
//! facts (triple, pointer width, endianness, calling convention) and the
//! emitted bytes' object format are both verified against the selected
//! descriptor. Both hosts use `opt_level=speed`; this changes generated
//! instructions without changing the host ABI or object format.

mod abi;
mod emit;
pub mod target;

pub use target::{CallingConvention, Endianness, ObjectFormat, Target, TargetError};

use std::fmt;

use cranelift_codegen::isa;
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_module::{Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::VerifiedMir;
use yom_source::{SourceMap, SourceSpan};
use yom_types::{Primitive, Type};

/// Which entry point wrapper (if any) to emit alongside the Yom functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryPoint {
    /// Emit the native entry wrapper (`main(argc, argv)` on Linux,
    /// `wmain(argc, wide argv)` on Windows) that captures the raw
    /// startup argument snapshot (ADR-029) and calls the Yom function
    /// named `main`. The Yom function itself stays parameterless.
    Main,
    /// Emit the native entry wrapper that calls the test body at this
    /// index in `MirModule::tests` order. Test wrappers capture an
    /// empty snapshot, so test entries always observe no arguments.
    Test(usize),
    /// Emit only the Yom functions and test bodies without a native
    /// entry wrapper (and without any startup/runtime-init import).
    None,
}

/// An emitted relocatable object (ELF on a Linux host, COFF on a Windows
/// host — always the selected host target's format).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectArtifact {
    /// The complete object file bytes.
    pub bytes: Vec<u8>,
}

/// An internal failure while lowering verified MIR to an object file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    /// The selected target is not the compiling host's target, the host is
    /// unsupported, or the pinned Cranelift build cannot target it.
    UnsupportedTarget(String),
    /// The requested entry point or test does not exist.
    MissingEntryPoint(String),
    /// The entry point has a signature that Phase 1 cannot use as a C `main`.
    UnsupportedEntryPoint(String),
    /// The module contains a type or operation that Phase 1 codegen cannot
    /// lower (which should have been rejected earlier in the pipeline).
    Unsupported(String),
    /// A Cranelift module declaration/definition operation failed.
    Module(String),
    /// Final object emission failed.
    Object(String),
}

impl CodegenError {
    /// Converts this internal failure into an `E9002` diagnostic for the driver.
    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic::error(
            DiagnosticCode::CODEGEN_ERROR,
            format!("internal compiler error: code generation failed: {self}"),
        )
    }
}

impl fmt::Display for CodegenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedTarget(message) => write!(formatter, "unsupported target: {message}"),
            Self::MissingEntryPoint(message) => write!(formatter, "missing entry point: {message}"),
            Self::UnsupportedEntryPoint(message) => {
                write!(formatter, "unsupported entry point: {message}")
            }
            Self::Unsupported(message) => formatter.write_str(message),
            Self::Module(message) => write!(formatter, "module error: {message}"),
            Self::Object(message) => write!(formatter, "object emission error: {message}"),
        }
    }
}

impl std::error::Error for CodegenError {}

/// Emits a host-native object from verified MIR.
///
/// [`Target::DEFAULT`] selects ELF with the System V ABI on Linux x86-64
/// and COFF with the Windows x64 ABI on Windows x86-64 MSVC. Both use
/// Cranelift `opt_level=speed`.
/// On an unsupported host it fails with
/// [`CodegenError::UnsupportedTarget`] and produces no artifact. `entry`
/// selects the optional native entry wrapper; `sources` is used only to
/// map trap spans to 1-based line/column locations for runtime fatal
/// messages. The API accepts only [`VerifiedMir`], so unverified MIR
/// cannot reach codegen.
pub fn emit_object(
    verified: &VerifiedMir,
    entry: EntryPoint,
    sources: &SourceMap,
) -> Result<ObjectArtifact, CodegenError> {
    emit_object_for_target(verified, entry, sources, Target::DEFAULT)
}

/// Emits an object from verified MIR for an explicitly selected `target`.
///
/// Host-only (ADR-026): unless `Target::host() == Some(target)` — checked
/// through the shared [`Target::native_emission_supported`] predicate —
/// the selected target is rejected with
/// [`CodegenError::UnsupportedTarget`] before Cranelift is asked for an
/// ISA, so no artifact is produced. A foreign descriptor is rejected on a
/// supported host and every descriptor is rejected on an unsupported
/// host; a matching injected runtime archive (a driver concern) cannot
/// authorize a foreign target here. For the host target the Cranelift
/// target name comes from the target descriptor instead of a hard-coded
/// triple, the finished ISA's actual facts (triple, pointer width,
/// endianness and default calling convention) are verified against the
/// descriptor before any object construction, and the emitted bytes are
/// verified to carry the descriptor's object format before returning.
pub fn emit_object_for_target(
    verified: &VerifiedMir,
    entry: EntryPoint,
    sources: &SourceMap,
    target: Target,
) -> Result<ObjectArtifact, CodegenError> {
    if !target.native_emission_supported() {
        return Err(CodegenError::UnsupportedTarget(match Target::host() {
            Some(host) => format!(
                "target `{}` is described but native emission is not enabled on \
                 this host (host target is `{}`); cross-compilation is not supported",
                target.triple(),
                host.triple()
            ),
            None => format!(
                "target `{}` is described but native emission is not enabled on \
                 this host (unsupported host)",
                target.triple()
            ),
        }));
    }
    let isa_builder = isa::lookup_by_name(target.triple())
        .map_err(|error| CodegenError::UnsupportedTarget(error.to_string()))?;
    let mut config = settings::builder();
    config
        .set("opt_level", "speed")
        .map_err(|error| CodegenError::Unsupported(error.to_string()))?;
    let flags = settings::Flags::new(config);
    let target_isa = isa_builder
        .finish(flags)
        .map_err(|error| CodegenError::UnsupportedTarget(error.to_string()))?;
    verify_isa_matches_target(
        target,
        &target_isa.triple().to_string(),
        target_isa.pointer_bytes(),
        &format!("{:?}", target_isa.endianness()),
        target_isa.default_call_conv(),
    )?;
    let object_builder = ObjectBuilder::new(
        target_isa,
        "yom-object",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|error| CodegenError::Module(error.to_string()))?;
    let module = ObjectModule::new(object_builder);
    let mir = verified.module();
    let mut context = emit::CodegenContext::new(module, mir, sources, target)?;
    context.emit_module(entry)?;
    let product = context.finish();
    let bytes = product
        .emit()
        .map_err(|error| CodegenError::Object(error.to_string()))?;
    verify_object_format_matches(target, &bytes)?;
    Ok(ObjectArtifact { bytes })
}

/// Verifies that finished object `bytes` carry `target`'s object format:
/// ELF magic for Linux, COFF AMD64 machine (`0x8664`) with a full 20-byte
/// file header for Windows. This is the post-emission half of the ADR-026
/// format check: the ISA triple check (`verify_isa_matches_target`) pins
/// the format Cranelift was asked for before construction; this pins the
/// format actually produced, and fails before any artifact reaches the
/// caller.
pub(crate) fn verify_object_format_matches(
    target: Target,
    bytes: &[u8],
) -> Result<(), CodegenError> {
    let is_coff_amd64 = bytes.len() >= 20 && u16::from_le_bytes([bytes[0], bytes[1]]) == 0x8664;
    let matches = match target.object_format() {
        ObjectFormat::Elf => bytes.starts_with(b"\x7fELF"),
        ObjectFormat::Coff => is_coff_amd64,
    };
    if matches {
        Ok(())
    } else {
        Err(CodegenError::Object(format!(
            "emitted object for target `{}` does not have the expected {:?} object format",
            target.triple(),
            target.object_format()
        )))
    }
}

/// Maps a target descriptor's calling convention to Cranelift's.
///
/// This is the single place where the descriptor's convention becomes
/// effective: every signature codegen builds (Yom functions, the native
/// entry wrapper and runtime imports) takes its `call_conv` from here.
pub(crate) const fn call_conv_for_target(target: Target) -> CallConv {
    match target.calling_convention() {
        CallingConvention::SystemV => CallConv::SystemV,
        CallingConvention::WindowsX64 => CallConv::WindowsFastcall,
    }
}

/// Verifies that finished Cranelift ISA facts match a target descriptor.
///
/// `isa_triple`, `pointer_bytes`, `isa_endianness` (the `Debug` name of
/// Cranelift's endianness, e.g. `"Little"`) and `isa_call_conv` are read
/// from the actual ISA in [`emit_object_for_target`]; the triple check also
/// pins the object format, because the ISA triple's OS determines whether
/// Cranelift emits ELF or COFF. A mismatch is an internal
/// [`CodegenError::UnsupportedTarget`] raised before emission.
pub(crate) fn verify_isa_matches_target(
    target: Target,
    isa_triple: &str,
    pointer_bytes: u8,
    isa_endianness: &str,
    isa_call_conv: CallConv,
) -> Result<(), CodegenError> {
    if Target::parse(isa_triple) != Ok(target) {
        return Err(CodegenError::UnsupportedTarget(format!(
            "selected target `{}` but the Cranelift ISA is `{isa_triple}`",
            target.triple()
        )));
    }
    if usize::from(pointer_bytes) != target.pointer_bytes() {
        return Err(CodegenError::UnsupportedTarget(format!(
            "selected target `{}` has {}-byte pointers but the Cranelift ISA has \
             {pointer_bytes}-byte pointers",
            target.triple(),
            target.pointer_bytes()
        )));
    }
    let expected_endianness = match target.endian() {
        Endianness::Little => "Little",
        Endianness::BigEndian => "Big",
    };
    if isa_endianness != expected_endianness {
        return Err(CodegenError::UnsupportedTarget(format!(
            "selected target `{}` is {expected_endianness}-endian but the Cranelift \
             ISA is {isa_endianness}-endian",
            target.triple()
        )));
    }
    let expected_call_conv = call_conv_for_target(target);
    if isa_call_conv != expected_call_conv {
        return Err(CodegenError::UnsupportedTarget(format!(
            "selected target `{}` uses {expected_call_conv:?} but the Cranelift ISA \
             defaults to {isa_call_conv:?}",
            target.triple()
        )));
    }
    Ok(())
}

/// Builds a Cranelift signature for a Yom function/test from its MIR locals
/// on `target`: machine types and the calling convention come from the
/// selected descriptor, threaded through by the caller.
pub(crate) fn signature_for_function(
    target: Target,
    module: &ObjectModule,
    function: &yom_mir::MirFunction,
) -> Result<cranelift_codegen::ir::Signature, CodegenError> {
    let mut signature = module.make_signature();
    signature.call_conv = call_conv_for_target(target);
    for param in &function.params {
        let Some(local) = function.locals.get(param.index()) else {
            return Err(CodegenError::Unsupported(format!(
                "function `{}` has an out-of-range parameter {param}",
                function.name
            )));
        };
        // `mut` parameters are passed as pointers to the caller's
        // local slot (copy-in at entry, store-back on every normal
        // return), so their ABI type is always the target's pointer type.
        let machine = if local.param_mode.is_exclusive() {
            abi::pointer_machine_type(target).ok_or_else(|| {
                CodegenError::Unsupported(format!(
                    "function `{}` parameter pointer has no machine type on target `{}`",
                    function.name,
                    target.triple()
                ))
            })?
        } else {
            let Some(machine) = abi::machine_type_for_target(target, local.ty) else {
                return Err(CodegenError::Unsupported(format!(
                    "function `{}` parameter has unsupported type `{}`",
                    function.name, local.ty
                )));
            };
            machine
        };
        signature
            .params
            .push(cranelift_codegen::ir::AbiParam::new(machine));
    }
    if let Some(return_machine) = abi::machine_type_for_target(target, function.return_type) {
        signature
            .returns
            .push(cranelift_codegen::ir::AbiParam::new(return_machine));
    } else if !function.return_type.is_void() {
        return Err(CodegenError::Unsupported(format!(
            "function `{}` has unsupported return type `{}`",
            function.name, function.return_type
        )));
    }
    Ok(signature)
}

/// The exported native entry symbol for `target` (ADR-029): Linux
/// programs export C `main`, Windows MSVC programs export `wmain` so
/// the wide CRT startup passes wide argument units. The Yom-level
/// `fn main()` signature is unchanged (no parameters, `void` or
/// `int` return); only this generated wrapper crosses the OS boundary.
pub(crate) const fn native_entry_symbol(target: Target) -> &'static str {
    match target {
        Target::LinuxX86_64 => "main",
        Target::WindowsX86_64 => "wmain",
    }
}

/// Builds the native entry wrapper signature for `target` (ADR-029):
/// `int main(int argc, char **argv)` on Linux, `int wmain(int argc,
/// wchar_t **argv)` on Windows — machine parameters `(i32, pointer)`
/// and an `i32` return through the target's C calling convention.
/// The Windows CRT also passes a third environment argument in a
/// register the two-parameter signature simply never reads.
pub(crate) fn entry_signature(
    module: &ObjectModule,
    target: Target,
) -> cranelift_codegen::ir::Signature {
    let mut signature = module.make_signature();
    signature.call_conv = call_conv_for_target(target);
    for machine in [
        cranelift_codegen::ir::types::I32,
        cranelift_codegen::ir::types::I64,
    ] {
        signature
            .params
            .push(cranelift_codegen::ir::AbiParam::new(machine));
    }
    signature.returns.push(cranelift_codegen::ir::AbiParam::new(
        cranelift_codegen::ir::types::I32,
    ));
    signature
}

/// Declares the exported native entry wrapper in `module` for
/// `target` under [`native_entry_symbol`].
pub(crate) fn declare_entry(
    module: &mut ObjectModule,
    target: Target,
) -> Result<cranelift_module::FuncId, CodegenError> {
    let signature = entry_signature(module, target);
    module
        .declare_function(native_entry_symbol(target), Linkage::Export, &signature)
        .map_err(|error| CodegenError::Module(error.to_string()))
}

/// Maps a trap category to the numeric code passed to `yom_trap`.
pub(crate) const fn trap_code(kind: yom_mir::TrapKind) -> i64 {
    match kind {
        yom_mir::TrapKind::Overflow => 1,
        yom_mir::TrapKind::DivideByZero => 2,
        yom_mir::TrapKind::AssertionFailed => 3,
        yom_mir::TrapKind::PreconditionFailed => 5,
        yom_mir::TrapKind::PostconditionFailed => 6,
        yom_mir::TrapKind::InvariantFailed => 7,
        yom_mir::TrapKind::BoundsCheck => 5,
        yom_mir::TrapKind::AllocationFailed => 6,
        yom_mir::TrapKind::Unreachable => 4,
    }
}

/// Maps a trap category to a User trap code embedded after the runtime call.
pub(crate) const fn trap_user_code(kind: yom_mir::TrapKind) -> u8 {
    match kind {
        yom_mir::TrapKind::Overflow => 1,
        yom_mir::TrapKind::DivideByZero => 2,
        yom_mir::TrapKind::AssertionFailed => 3,
        yom_mir::TrapKind::PreconditionFailed => 5,
        yom_mir::TrapKind::PostconditionFailed => 6,
        yom_mir::TrapKind::InvariantFailed => 7,
        yom_mir::TrapKind::BoundsCheck => 8,
        yom_mir::TrapKind::AllocationFailed => 9,
        yom_mir::TrapKind::Unreachable => 4,
    }
}

/// Maps a contract trap category to the runtime clause-kind code (0 requires,
/// 1 ensures, 2 invariant).
pub(crate) const fn contract_clause_code(kind: yom_mir::TrapKind) -> Option<i64> {
    match kind {
        yom_mir::TrapKind::PreconditionFailed => Some(0),
        yom_mir::TrapKind::PostconditionFailed => Some(1),
        yom_mir::TrapKind::InvariantFailed => Some(2),
        _ => None,
    }
}

/// Maps a 1-based source span to a `(line, column)` pair, defaulting to
/// `(0, 0)` when the span's file is not in the map.
pub(crate) fn trap_location(sources: &SourceMap, span: SourceSpan) -> (i64, i64) {
    match sources.file(span.file()) {
        Some(file) => {
            let position = file.line_column(span.start());
            (position.line as i64, position.column as i64)
        }
        None => (0, 0),
    }
}

/// Returns whether `ty` is the Phase 1 `int` entry return type.
pub(crate) fn is_entry_int_type(ty: Type) -> bool {
    ty == Type::Primitive(Primitive::Int)
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::ir::types;
    use cranelift_codegen::isa::CallConv;
    use yom_types::{Primitive, Type};

    use super::{
        CodegenError, Target, abi, call_conv_for_target, native_entry_symbol,
        verify_isa_matches_target, verify_object_format_matches,
    };

    #[test]
    fn native_entry_symbols_are_main_on_linux_and_wmain_on_windows() {
        assert_eq!(native_entry_symbol(Target::LinuxX86_64), "main");
        assert_eq!(native_entry_symbol(Target::WindowsX86_64), "wmain");
    }

    #[test]
    fn calling_conventions_come_from_the_descriptor() {
        assert_eq!(call_conv_for_target(Target::LinuxX86_64), CallConv::SystemV);
        assert_eq!(
            call_conv_for_target(Target::WindowsX86_64),
            CallConv::WindowsFastcall
        );
    }

    #[test]
    fn isa_facts_matching_the_descriptor_are_accepted() {
        assert!(
            verify_isa_matches_target(
                Target::LinuxX86_64,
                "x86_64-unknown-linux-gnu",
                8,
                "Little",
                CallConv::SystemV,
            )
            .is_ok()
        );
        // Consistency is checkable for Windows facts too; emission itself
        // is gated separately by `Target::host()` in
        // `emit_object_for_target`.
        assert!(
            verify_isa_matches_target(
                Target::WindowsX86_64,
                "x86_64-pc-windows-msvc",
                8,
                "Little",
                CallConv::WindowsFastcall,
            )
            .is_ok()
        );
    }

    #[test]
    fn isa_fact_mismatches_are_rejected_with_the_specific_axis() {
        let cases: [(&str, u8, &str, CallConv, &str); 4] = [
            (
                "x86_64-pc-windows-msvc",
                8,
                "Little",
                CallConv::SystemV,
                "Cranelift ISA is",
            ),
            (
                "x86_64-unknown-linux-gnu",
                4,
                "Little",
                CallConv::SystemV,
                "4-byte pointers",
            ),
            (
                "x86_64-unknown-linux-gnu",
                8,
                "Big",
                CallConv::SystemV,
                "Big-endian",
            ),
            (
                "x86_64-unknown-linux-gnu",
                8,
                "Little",
                CallConv::WindowsFastcall,
                "WindowsFastcall",
            ),
        ];
        for (triple, width, endian, conv, needle) in cases {
            let error = verify_isa_matches_target(Target::LinuxX86_64, triple, width, endian, conv)
                .expect_err("mismatched ISA facts must be rejected");
            assert!(
                matches!(error, CodegenError::UnsupportedTarget(_)),
                "{error}"
            );
            assert!(error.to_string().contains(needle), "{error}");
        }
    }

    #[test]
    fn object_format_checks_accept_only_the_descriptors_format() {
        // Minimal ELF header bytes and a minimal COFF header whose
        // machine field is IMAGE_FILE_MACHINE_AMD64 (0x8664 little-endian).
        let elf = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0";
        let mut coff = vec![0u8; 20];
        coff[0] = 0x64;
        coff[1] = 0x86;
        assert!(verify_object_format_matches(Target::LinuxX86_64, elf).is_ok());
        assert!(verify_object_format_matches(Target::WindowsX86_64, &coff).is_ok());
        for (target, bytes) in [
            (Target::LinuxX86_64, &coff[..]),
            (Target::WindowsX86_64, &elf[..]),
            (Target::WindowsX86_64, &coff[..19]),
            (Target::LinuxX86_64, &elf[..3]),
            (Target::WindowsX86_64, &b""[..]),
        ] {
            let error = verify_object_format_matches(target, bytes)
                .expect_err("wrong object format must be rejected");
            assert!(matches!(error, CodegenError::Object(_)), "{error}");
            assert!(error.to_string().contains(target.triple()), "{error}");
        }
    }

    #[test]
    fn machine_types_follow_the_selected_target() {
        for target in Target::ALL {
            assert_eq!(abi::pointer_machine_type(target), Some(types::I64));
            for (primitive, expected) in [
                (Primitive::Int, Some(types::I64)),
                (Primitive::Usize, Some(types::I64)),
                (Primitive::String, Some(types::I64)),
                (Primitive::Buffer, Some(types::I64)),
                (Primitive::Bool, Some(types::I8)),
                (Primitive::F32, Some(types::F32)),
                (Primitive::Void, None),
            ] {
                assert_eq!(
                    abi::machine_type_for_target(target, Type::Primitive(primitive)),
                    expected,
                    "{target} {primitive}"
                );
            }
            // ADR-029: both sealed owned handles use the target's
            // pointer ABI type, never a scalar primitive's.
            // ADR-030: `JsonValue` is a third sealed handle with
            // the same pointer ABI type. ADR-031: `Child` is a
            // fourth, with the same pointer ABI type (the handle
            // value itself, never a slot address at the C boundary).
            for sealed in [
                Type::Arguments,
                Type::ProcessOutput,
                Type::JsonValue,
                Type::Child,
            ] {
                assert_eq!(
                    abi::machine_type_for_target(target, sealed),
                    abi::pointer_machine_type(target),
                    "{target} {sealed}"
                );
            }
        }
    }
}
