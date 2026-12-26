//! Native code generation for Yom using pinned Cranelift.
//!
//! Codegen accepts only the opaque [`VerifiedMir`] token
//! and emits an ELF object for `x86_64-unknown-linux-gnu`. It never accepts
//! raw MIR and performs no linking; `yom-driver` links the object with the
//! minimal runtime archive.

mod abi;
mod emit;

use std::fmt;

use cranelift_codegen::isa;
use cranelift_codegen::settings;
use cranelift_module::{Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::VerifiedMir;
use yom_source::{SourceMap, SourceSpan};
use yom_types::{Primitive, Type};

/// Which entry point wrapper (if any) to emit alongside the Yom functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryPoint {
    /// Emit a C-ABI `main` that calls the Yom function named `main`.
    Main,
    /// Emit a C-ABI `main` that calls the test body at this index in
    /// `MirModule::tests` order.
    Test(usize),
    /// Emit only the Yom functions and test bodies without a `main` wrapper.
    None,
}

/// An emitted relocatable ELF object for Linux x86-64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectArtifact {
    /// The complete object file bytes.
    pub bytes: Vec<u8>,
}

/// An internal failure while lowering verified MIR to an object file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    /// The pinned Cranelift build cannot target x86-64 Linux.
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

/// Emits a Linux x86-64 ELF object from verified MIR.
///
/// `entry` selects the optional C-ABI `main` wrapper; `sources` is used only to
/// map trap spans to 1-based line/column locations for runtime fatal messages.
/// The API accepts only [`VerifiedMir`], so unverified MIR cannot reach codegen.
pub fn emit_object(
    verified: &VerifiedMir,
    entry: EntryPoint,
    sources: &SourceMap,
) -> Result<ObjectArtifact, CodegenError> {
    let isa_builder = isa::lookup_by_name("x86_64-unknown-linux-gnu")
        .map_err(|error| CodegenError::UnsupportedTarget(error.to_string()))?;
    let flags = settings::Flags::new(settings::builder());
    let target_isa = isa_builder
        .finish(flags)
        .map_err(|error| CodegenError::UnsupportedTarget(error.to_string()))?;
    let object_builder = ObjectBuilder::new(
        target_isa,
        "yom-object",
        cranelift_module::default_libcall_names(),
    )
    .map_err(|error| CodegenError::Module(error.to_string()))?;
    let module = ObjectModule::new(object_builder);
    let mir = verified.module();
    let mut context = emit::CodegenContext::new(module, mir, sources)?;
    context.emit_module(entry)?;
    let product = context.finish();
    let bytes = product
        .emit()
        .map_err(|error| CodegenError::Object(error.to_string()))?;
    Ok(ObjectArtifact { bytes })
}

/// Builds a Cranelift signature for a Yom function/test from its MIR locals.
pub(crate) fn signature_for_function(
    module: &ObjectModule,
    function: &yom_mir::MirFunction,
) -> Result<cranelift_codegen::ir::Signature, CodegenError> {
    let mut signature = module.make_signature();
    for param in &function.params {
        let Some(local) = function.locals.get(param.index()) else {
            return Err(CodegenError::Unsupported(format!(
                "function `{}` has an out-of-range parameter {param}",
                function.name
            )));
        };
        // `mut` parameters are passed as pointers to the caller's
        // local slot (copy-in at entry, store-back on every normal
        // return), so their ABI type is always a pointer.
        let machine = if local.param_mode.is_exclusive() {
            cranelift_codegen::ir::types::I64
        } else {
            let Some(machine) = abi::machine_type(local.ty) else {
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
    if let Some(return_machine) = abi::machine_type(function.return_type) {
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

/// Builds the C-ABI `main() -> i32` wrapper signature.
pub(crate) fn main_signature(module: &ObjectModule) -> cranelift_codegen::ir::Signature {
    let mut signature = module.make_signature();
    signature.returns.push(cranelift_codegen::ir::AbiParam::new(
        cranelift_codegen::ir::types::I32,
    ));
    signature
}

/// Declares an exported C `main` wrapper in `module`.
pub(crate) fn declare_main(
    module: &mut ObjectModule,
) -> Result<cranelift_module::FuncId, CodegenError> {
    let signature = main_signature(module);
    module
        .declare_function("main", Linkage::Export, &signature)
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
