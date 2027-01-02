//! Type inference and checking for the Phase 1 foundation.

mod collections;
mod contracts;
mod conversions;
mod generics;
mod protocols;
mod traits;
pub use contracts::{EffectiveContractClause, EffectiveContracts};
pub use generics::{GenericInstance, GenericParameter, GenericSlot, MAX_GENERIC_INSTANCES};
use protocols::Protocol;
pub use protocols::{ProtocolPrimitiveFunction, ProtocolPrimitiveOp};

use std::collections::{HashMap, HashSet};

use yom_ast::{
    AssignOp, BinaryOp, Block, ContractClause, ContractKind, Expr, ExprKind, FieldInit, ForSource,
    Function, Ident, InvariantClause, MatchArm, Module, ParamMode, ResultSelector, Stmt, StmtKind,
    TraitDecl, TypeExpr, UnaryOp,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic, Severity};
use yom_resolve::{Resolution, SymbolId, SymbolKind, TrustedPrivateOp};
use yom_source::{SourceId, SourceSpan};

use crate::collection::{CollectionCallInfo, CollectionInfo, CollectionKind, CollectionOp};
use crate::ops::{negative_literal_fits, unsigned_literal_fits};
use crate::primitive::{ArrayElement, Layout, OwnershipCategory, Primitive, Type};
use crate::{MAX_AGGREGATE_BYTES, MAX_ARRAY_LENGTH};

use crate::layout::{HANDLE_LAYOUT, align_up as checked_align_up, array_layout, slot_layout};

enum LayoutCheckError {
    Cycle { name: String },
    Layout(String),
}

/// Checked metadata for one struct field.
#[derive(Clone, Debug, PartialEq)]
pub struct StructFieldInfo {
    /// Field name.
    pub name: String,
    /// Checked field type.
    pub ty: Type,
    /// Byte offset in the struct layout.
    pub offset: usize,
    /// Whether the field declares a default expression.
    pub has_default: bool,
    /// Field declaration span.
    pub span: SourceSpan,
}

/// Checked metadata for a struct method.
#[derive(Clone, Debug, PartialEq)]
pub struct MethodInfo {
    /// Method symbol.
    pub symbol: SymbolId,
    /// Receiver mode.
    pub receiver: Option<yom_ast::ReceiverMode>,
    /// Parameter types excluding the receiver.
    pub params: Vec<Type>,
    /// Parameter ownership modes excluding the receiver (P3.01).
    pub param_modes: Vec<ParamMode>,
    /// Parameter names excluding the receiver, parallel to `params`.
    pub param_names: Vec<String>,
    /// Return type.
    pub return_type: Type,
}

/// Checked signature of one module-level function, exposed so an
/// importing module can check qualified calls through the ordinary
/// function-call rules (ADR-015) without re-deriving anything from
/// source spelling.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionInfo {
    /// Parameter types in declaration order.
    pub params: Vec<Type>,
    /// Parameter ownership modes parallel to `params`.
    pub param_modes: Vec<ParamMode>,
    /// Parameter names parallel to `params`, for diagnostics.
    pub param_names: Vec<String>,
    /// Checked return type.
    pub return_type: Type,
}

/// One of the four compiler-provided OS enums (ADR-029): the closed
/// error/termination identities shared by the `std.fs`, `std.env` and
/// `std.process` catalog signatures. Each is a distinct Copy enum
/// recognized by identity (never spelling alone); tags start at 0 in
/// the order [`OsEnum::variants`] lists, and only `Termination`
/// variants carry a payload (`Exited(int)` / `Signaled(int)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OsEnum {
    /// `FileError`: `InvalidPath`, `NotFound`, `PermissionDenied`,
    /// `InvalidText`, `TooLarge`, `Io` (all unit variants).
    FileError,
    /// `EnvError`: `InvalidName`, `InvalidText`, `Io` (all unit).
    EnvError,
    /// `ProcessError`: `InvalidPath`, `InvalidArgument`, `Launch`,
    /// `Capture`, `Wait` (all unit).
    ProcessError,
    /// `Termination`: `Exited(int)`, `Signaled(int)`.
    Termination,
}

impl OsEnum {
    /// All four compiler-provided OS enums.
    pub const ALL: [OsEnum; 4] = [
        OsEnum::FileError,
        OsEnum::EnvError,
        OsEnum::ProcessError,
        OsEnum::Termination,
    ];

    /// Returns the source spelling of this OS enum type.
    pub fn name(self) -> &'static str {
        match self {
            OsEnum::FileError => "FileError",
            OsEnum::EnvError => "EnvError",
            OsEnum::ProcessError => "ProcessError",
            OsEnum::Termination => "Termination",
        }
    }

    /// Returns this enum's variant names in tag order (tags start
    /// at 0): `FileError` is `InvalidPath, NotFound,
    /// PermissionDenied, InvalidText, TooLarge, Io`; `EnvError` is
    /// `InvalidName, InvalidText, Io`; `ProcessError` is
    /// `InvalidPath, InvalidArgument, Launch, Capture, Wait`;
    /// `Termination` is `Exited, Signaled`.
    pub fn variants(self) -> &'static [&'static str] {
        match self {
            OsEnum::FileError => &FILE_ERROR_VARIANTS,
            OsEnum::EnvError => &ENV_ERROR_VARIANTS,
            OsEnum::ProcessError => &PROCESS_ERROR_VARIANTS,
            OsEnum::Termination => &TERMINATION_VARIANTS,
        }
    }
}

/// The `FileError` variant names in tag order (ADR-029).
const FILE_ERROR_VARIANTS: [&str; 6] = [
    "InvalidPath",
    "NotFound",
    "PermissionDenied",
    "InvalidText",
    "TooLarge",
    "Io",
];

/// The `EnvError` variant names in tag order (ADR-029).
const ENV_ERROR_VARIANTS: [&str; 3] = ["InvalidName", "InvalidText", "Io"];

/// The `ProcessError` variant names in tag order (ADR-029).
const PROCESS_ERROR_VARIANTS: [&str; 5] = [
    "InvalidPath",
    "InvalidArgument",
    "Launch",
    "Capture",
    "Wait",
];

/// The `Termination` variant names in tag order (ADR-029); both
/// carry one `int` payload.
const TERMINATION_VARIANTS: [&str; 2] = ["Exited", "Signaled"];

/// Returns the OS enum named `name`, if `name` is one of the four
/// compiler-provided OS enum spellings (ADR-029).
fn os_enum_from_name(name: &str) -> Option<OsEnum> {
    OsEnum::ALL.into_iter().find(|os| os.name() == name)
}

/// Returns whether `name` is one of the sealed-owner type names
/// `Arguments` / `ProcessOutput` (ADR-029), `JsonValue`
/// (ADR-030) or `Child` (ADR-031). The names remain reserved
/// against struct/enum declarations (`E2023`); in type position
/// they denote the sealed owner types returned by
/// [`sealed_type_from_name`], and in value position they have no
/// constructor syntax at all.
fn is_reserved_sealed_type(name: &str) -> bool {
    matches!(name, "Arguments" | "ProcessOutput" | "JsonValue" | "Child")
}

/// Compiler-known protocol trait names reserved in the type namespace
/// (ADR-032, owner decision U-9).
pub const PROTOCOL_TRAIT_NAMES: [&str; 9] = [
    "Copy",
    "Clone",
    "Transfer",
    "ShareSafe",
    "Equatable",
    "Hashable",
    "Ordered",
    "Iterator",
    "Display",
];

/// Returns whether `name` is a reserved protocol trait name.
pub fn is_protocol_trait_name(name: &str) -> bool {
    PROTOCOL_TRAIT_NAMES.contains(&name)
}

/// Returns the sealed owned type named `name` (ADR-029/ADR-030/
/// ADR-031), if it is one of the sealed-owner spellings. No sealed
/// type is a primitive, an array element or a constructor type:
/// values are obtainable only from the compiler-provided
/// operations, or — except for `Child`, which is never cloneable
/// (ADR-031) — by an explicit `clone` of such a value.
fn sealed_type_from_name(name: &str) -> Option<Type> {
    match name {
        "Arguments" => Some(Type::Arguments),
        "ProcessOutput" => Some(Type::ProcessOutput),
        "JsonValue" => Some(Type::JsonValue),
        "Child" => Some(Type::Child),
        _ => None,
    }
}

/// Returns the payload type of `os`'s variant at `tag`: `int` for
/// both `Termination` variants, empty for every other variant.
fn os_variant_payload(os: OsEnum, _tag: usize) -> Vec<Type> {
    match os {
        OsEnum::Termination => vec![Type::int()],
        OsEnum::FileError | OsEnum::EnvError | OsEnum::ProcessError => Vec::new(),
    }
}

/// The `JsonError` variant names in tag order (ADR-030, D-A4-3).
pub const JSON_ERROR_VARIANTS: [&str; 9] = [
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

/// Returns the payload type of `JsonError`'s variant at `tag`:
/// `int` for tags 0-5 (the parse offsets), empty for the unit
/// variants 6-8.
fn json_error_variant_payload(tag: usize) -> Vec<Type> {
    if tag < 6 {
        vec![Type::int()]
    } else {
        Vec::new()
    }
}

/// Returns the payload arity of the `JsonError` variant named
/// `variant`, if it is one of the nine canonical variants.
fn json_error_variant_arity(variant: &str) -> Option<usize> {
    JSON_ERROR_VARIANTS
        .iter()
        .position(|name| *name == variant)
        .map(|tag| json_error_variant_payload(tag).len())
}

/// Compiler-defined unit enums, distinguished by origin, not layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompilerNominal {
    /// Input operations (ADR-020).
    InputError,
    /// Checked integer conversions (ADR-043).
    ConversionError,
    /// Checked conversions involving a floating type (ADR-047).
    FloatConversionError,
}

impl CompilerNominal {
    fn lookup(name: &str) -> Option<Self> {
        match name {
            "InputError" => Some(Self::InputError),
            "ConversionError" => Some(Self::ConversionError),
            "FloatConversionError" => Some(Self::FloatConversionError),
            _ => None,
        }
    }

    /// Source name for diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            Self::InputError => "InputError",
            Self::ConversionError => "ConversionError",
            Self::FloatConversionError => "FloatConversionError",
        }
    }

    /// Unit variants in discriminant order.
    pub fn variants(self) -> &'static [&'static str] {
        match self {
            Self::InputError => &INPUT_ERROR_VARIANTS,
            Self::ConversionError => &["OutOfRange"],
            Self::FloatConversionError => &["NonFinite", "OutOfRange", "Inexact"],
        }
    }
}

/// A symbol-independent canonical type descriptor (ADR-020, P3.23):
/// the semantic identity of a compiler-known type, used to carry a
/// bundled module's exported signature into its importer without ever
/// passing an exporter-local enum symbol number across checkers. A
/// `Result` success of `Primitive::Void` is the unit-`Ok` form.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CanonicalType {
    /// A primitive type (including `void` as a `Result` success).
    Primitive(Primitive),
    /// A compiler-provided unit enum.
    Nominal(CompilerNominal),
    /// One of the four compiler-provided OS enums (ADR-029).
    Os(OsEnum),
    /// The sealed `Arguments` owned handle (ADR-029).
    Arguments,
    /// The sealed `ProcessOutput` owned handle (ADR-029).
    ProcessOutput,
    /// The sealed `JsonValue` owned handle (ADR-030).
    JsonValue,
    /// The sealed `Child` owned handle (ADR-031).
    Child,
    /// The compiler-provided `JsonError` Copy enum (ADR-030):
    /// tags 0-5 carry one `int` payload, 6-8 are unit variants.
    JsonError,
    /// `Option[T]` keyed by its canonical payload.
    Option(Box<CanonicalType>),
    /// `Result[T, E]` keyed by its canonical ordered payload pair.
    Result(Box<CanonicalType>, Box<CanonicalType>),
    /// A fixed array of a canonical primitive element type.
    Array(Box<CanonicalType>, usize),
}

impl CanonicalType {
    /// Returns the readable diagnostic spelling of this canonical type.
    pub fn display_name(&self) -> String {
        match self {
            Self::Primitive(primitive) => primitive.name().to_owned(),
            Self::Nominal(kind) => kind.name().to_owned(),
            Self::Os(os) => os.name().to_owned(),
            Self::Arguments => "Arguments".to_owned(),
            Self::ProcessOutput => "ProcessOutput".to_owned(),
            Self::JsonValue => "JsonValue".to_owned(),
            Self::Child => "Child".to_owned(),
            Self::JsonError => "JsonError".to_owned(),
            Self::Option(payload) => format!("Option[{}]", payload.display_name()),
            Self::Result(success, error) => {
                format!(
                    "Result[{}, {}]",
                    success.display_name(),
                    error.display_name()
                )
            }
            Self::Array(element, length) => format!("[{}; {length}]", element.display_name()),
        }
    }
}

/// One imported function's signature in canonical form (ADR-020,
/// widened by P3.40): primitive, `Option[int]`/`Option[string]`, and
/// `Result[int, InputError]` parameters, with primitive,
/// `Option[int]`/`Option[string]`, or reviewed `ResultOfInput`
/// returns, keyed by semantic identity rather than exporter-local
/// symbols. The importer materializes it with its own interners
/// before checking any use.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalFunctionInfo {
    /// Canonical parameter types in declaration order.
    pub params: Vec<CanonicalType>,
    /// Parameter ownership modes parallel to `params`.
    pub param_modes: Vec<ParamMode>,
    /// Parameter names parallel to `params`, for diagnostics.
    pub param_names: Vec<String>,
    /// Canonical return type.
    pub return_type: CanonicalType,
    /// Export declaration span, used as the first-mention span when an
    /// imported specialization is interned in the importer.
    pub span: SourceSpan,
}

/// One trusted private operation (ADR-029/ADR-030/ADR-031): the
/// six compiler intrinsics behind the bundled `std.env` wrappers
/// (the five argument-list operations plus environment lookup),
/// the four `std.fs` and four `std.bytes` operations (ADR-046), the
/// eight behind the bundled `std.json` wrappers, and the sixteen
/// behind the bundled `std.process` wrappers (the six ADR-029
/// capture operations plus the ten ADR-031 interactive-child
/// operations, appended in descriptor order). This enum is the single
/// descriptor source for the operation spellings, parameter modes,
/// parameter names, canonical parameter types and result shared by
/// the resolver identities ([`TrustedPrivateOp`]), the catalog
/// signatures materialized for importers, the checker call path and
/// HIR lowering; no peer crate keeps a second mode or signature
/// list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EnvOp {
    /// `__env_args() -> Result[Arguments, EnvError]`: snapshot the
    /// native program arguments, excluding the executable.
    Args,
    /// `__env_empty_args() -> Arguments`: a fresh empty argument list.
    EmptyArgs,
    /// `__env_append(mut args: Arguments, move value: string)`: append
    /// one owned string to the list in place, leaving it usable.
    Append,
    /// `__env_count(args: Arguments) -> int`: the number of entries.
    Count,
    /// `__env_at(args: Arguments, index: int) -> Option[string]`: a
    /// fresh owned copy of one entry, or absence out of range.
    At,
    /// `__env_get(name: string) -> Result[Option[string], EnvError]`:
    /// the value of one environment variable (bound only in the
    /// trusted `std.env` source), absence when unset.
    Get,
    /// `__fs_read_text(path: string) -> Result[string, FileError]`:
    /// the whole UTF-8 text contents of one file (bound only in the
    /// trusted `std.fs` source).
    ReadText,
    /// `__fs_write_text(path: string, text: string) ->
    /// Result[void, FileError]`: create or truncate a file with the
    /// given text and flush it (bound only in the trusted `std.fs`
    /// source).
    WriteText,
    /// `__json_parse(text: string) -> Result[JsonValue, JsonError]`:
    /// validate and parse one JSON text into an owned value (bound
    /// only in the trusted `std.json` source, ADR-030).
    JsonParse,
    /// `__json_serialize(value: JsonValue) -> string`: the canonical
    /// compact serialization of one owned value (bound only in the
    /// trusted `std.json` source).
    JsonSerialize,
    /// `__json_field(value: JsonValue, key: string) ->
    /// Result[Option[JsonValue], JsonError]`: an independent owned
    /// subtree for one object member, or absence when missing
    /// (bound only in the trusted `std.json` source).
    JsonField,
    /// `__json_at(value: JsonValue, index: int) ->
    /// Result[Option[JsonValue], JsonError]`: an independent owned
    /// subtree for one array element, or absence out of range
    /// (bound only in the trusted `std.json` source).
    JsonAt,
    /// `__json_as_string(value: JsonValue) ->
    /// Result[string, JsonError]`: the decoded string of a JSON
    /// string value (bound only in the trusted `std.json` source).
    JsonAsString,
    /// `__json_as_int(value: JsonValue) -> Result[int, JsonError]`:
    /// the exact integer of a JSON integer token (bound only in the
    /// trusted `std.json` source).
    JsonAsInt,
    /// `__json_as_bool(value: JsonValue) -> Result[bool, JsonError]`:
    /// the boolean of a JSON boolean value (bound only in the
    /// trusted `std.json` source).
    JsonAsBool,
    /// `__json_is_null(value: JsonValue) -> bool`: whether the value
    /// is present JSON null (bound only in the trusted `std.json`
    /// source).
    JsonIsNull,
    /// `__process_run(executable: string, args: Arguments) ->
    /// Result[ProcessOutput, ProcessError]`: run one child process
    /// directly and capture its separated stdout/stderr and
    /// termination (bound only in the trusted `std.process`
    /// source, ADR-029 / `process-host.md`).
    ProcessRun,
    /// `__process_stdout(output: ProcessOutput) -> buffer`: an
    /// independent copy of the captured stdout bytes (bound only
    /// in the trusted `std.process` source).
    ProcessStdout,
    /// `__process_stderr(output: ProcessOutput) -> buffer`: an
    /// independent copy of the captured stderr bytes (bound only
    /// in the trusted `std.process` source).
    ProcessStderr,
    /// `__process_status(output: ProcessOutput) -> Termination`:
    /// the child's `Exited(int)` / `Signaled(int)` termination
    /// (bound only in the trusted `std.process` source).
    ProcessStatus,
    /// `__process_run_with_limit(executable: string, args:
    /// Arguments, max_bytes: int) -> Result[ProcessOutput,
    /// ProcessError]`: like `ProcessRun` with a caller-supplied
    /// per-stream capture limit (bound only in the trusted
    /// `std.process` source).
    ProcessRunWithLimit,
    /// `__process_run_streamed(executable: string, args:
    /// Arguments) -> Result[ProcessOutput, ProcessError]`: like
    /// `ProcessRun` but streaming (empty captured streams; the
    /// result carries the termination status) (bound only in the
    /// trusted `std.process` source).
    ProcessRunStreamed,
    /// `__process_spawn(executable: string, args: Arguments) ->
    /// Result[Child, ProcessError]`: launch one interactive child
    /// process directly and take its sealed owner (bound only in
    /// the trusted `std.process` source, ADR-031).
    ProcessSpawn,
    /// `__process_pump(mut child: Child, input: buffer, offset:
    /// int, timeout_ms: int) -> Result[int, ProcessError]`:
    /// write unconsumed input and drain the latest output chunks
    /// for one duplex step (bound only in the trusted
    /// `std.process` source, ADR-031).
    ProcessPump,
    /// `__process_stdout_chunk(child: Child) -> buffer`: an
    /// independent copy of the child's most recent stdout chunk
    /// (bound only in the trusted `std.process` source).
    ProcessStdoutChunk,
    /// `__process_stderr_chunk(child: Child) -> buffer`: an
    /// independent copy of the child's most recent stderr chunk
    /// (bound only in the trusted `std.process` source).
    ProcessStderrChunk,
    /// `__process_close_stdin(mut child: Child) ->
    /// Result[void, ProcessError]`: close the child's stdin
    /// idempotently before finalization (bound only in the
    /// trusted `std.process` source).
    ProcessCloseStdin,
    /// `__process_exited(child: Child) -> bool`: whether the
    /// child's direct exit has been observed (bound only in the
    /// trusted `std.process` source).
    ProcessExited,
    /// `__process_done(child: Child) -> bool`: whether the child
    /// has exited and both outputs have reached EOF (bound only
    /// in the trusted `std.process` source).
    ProcessDone,
    /// `__process_finish(mut child: Child) ->
    /// Result[Termination, ProcessError]`: finalize a done child
    /// and return its cached termination (bound only in the
    /// trusted `std.process` source).
    ProcessFinish,
    /// `__process_cancel(mut child: Child) ->
    /// Result[Termination, ProcessError]`: close the pipes,
    /// terminate a still-live direct child and return its
    /// termination (bound only in the trusted `std.process`
    /// source).
    ProcessCancel,
    /// `__process_stdin_closed(child: Child) -> bool`: whether
    /// the child's stdin is closed (bound only in the trusted
    /// `std.process` source).
    ProcessStdinClosed,
    /// ADR-046: `__fs_read_bytes`.
    ReadBytes,
    /// ADR-046: `__fs_write_bytes`.
    WriteBytes,
    /// ADR-046: `__buffer_store`.
    BufferStore,
    /// ADR-046: `__buffer_reserve`.
    BufferReserve,
    /// ADR-046: `__buffer_append_range`.
    BufferAppendRange,
    /// ADR-046: `__buffer_copy_within`.
    BufferCopyWithin,
}

impl EnvOp {
    /// All thirty-eight trusted operations, in catalog order: the
    /// six `std.env` operations, the two `std.fs` operations, the
    /// eight `std.json` operations, then the sixteen
    /// `std.process` operations (the six ADR-029 operations, then
    /// the ten ADR-031 interactive-child operations appended in
    /// descriptor order), then the two binary file operations and four
    /// generic buffer operations (ADR-046).
    pub const ALL: [EnvOp; 38] = [
        EnvOp::Args,
        EnvOp::EmptyArgs,
        EnvOp::Append,
        EnvOp::Count,
        EnvOp::At,
        EnvOp::Get,
        EnvOp::ReadText,
        EnvOp::WriteText,
        EnvOp::JsonParse,
        EnvOp::JsonSerialize,
        EnvOp::JsonField,
        EnvOp::JsonAt,
        EnvOp::JsonAsString,
        EnvOp::JsonAsInt,
        EnvOp::JsonAsBool,
        EnvOp::JsonIsNull,
        EnvOp::ProcessRun,
        EnvOp::ProcessStdout,
        EnvOp::ProcessStderr,
        EnvOp::ProcessStatus,
        EnvOp::ProcessRunWithLimit,
        EnvOp::ProcessRunStreamed,
        EnvOp::ProcessSpawn,
        EnvOp::ProcessPump,
        EnvOp::ProcessStdoutChunk,
        EnvOp::ProcessStderrChunk,
        EnvOp::ProcessCloseStdin,
        EnvOp::ProcessExited,
        EnvOp::ProcessDone,
        EnvOp::ProcessFinish,
        EnvOp::ProcessCancel,
        EnvOp::ProcessStdinClosed,
        EnvOp::ReadBytes,
        EnvOp::WriteBytes,
        EnvOp::BufferStore,
        EnvOp::BufferReserve,
        EnvOp::BufferAppendRange,
        EnvOp::BufferCopyWithin,
    ];

    /// The six trusted `std.env` operations, in catalog order: the
    /// five argument-list operations plus environment lookup.
    pub const ENV: [EnvOp; 6] = [
        EnvOp::Args,
        EnvOp::EmptyArgs,
        EnvOp::Append,
        EnvOp::Count,
        EnvOp::At,
        EnvOp::Get,
    ];

    /// The four trusted `std.fs` operations, in catalog order.
    pub const FS: [EnvOp; 4] = [
        EnvOp::ReadText,
        EnvOp::WriteText,
        EnvOp::ReadBytes,
        EnvOp::WriteBytes,
    ];
    /// Private in-place byte buffer operations.
    pub const BYTES: [EnvOp; 4] = [
        Self::BufferStore,
        Self::BufferReserve,
        Self::BufferAppendRange,
        Self::BufferCopyWithin,
    ];

    /// The eight trusted `std.json` operations, in catalog order.
    pub const JSON: [EnvOp; 8] = [
        EnvOp::JsonParse,
        EnvOp::JsonSerialize,
        EnvOp::JsonField,
        EnvOp::JsonAt,
        EnvOp::JsonAsString,
        EnvOp::JsonAsInt,
        EnvOp::JsonAsBool,
        EnvOp::JsonIsNull,
    ];

    /// The sixteen trusted `std.process` operations, in catalog
    /// order: the six ADR-029 operations, then the ten ADR-031
    /// interactive-child operations in descriptor order.
    pub const PROCESS: [EnvOp; 16] = [
        EnvOp::ProcessRun,
        EnvOp::ProcessStdout,
        EnvOp::ProcessStderr,
        EnvOp::ProcessStatus,
        EnvOp::ProcessRunWithLimit,
        EnvOp::ProcessRunStreamed,
        EnvOp::ProcessSpawn,
        EnvOp::ProcessPump,
        EnvOp::ProcessStdoutChunk,
        EnvOp::ProcessStderrChunk,
        EnvOp::ProcessCloseStdin,
        EnvOp::ProcessExited,
        EnvOp::ProcessDone,
        EnvOp::ProcessFinish,
        EnvOp::ProcessCancel,
        EnvOp::ProcessStdinClosed,
    ];

    /// Returns the resolver-side trusted identity of this operation.
    pub const fn trusted(self) -> TrustedPrivateOp {
        match self {
            EnvOp::Args => TrustedPrivateOp::EnvArgs,
            EnvOp::EmptyArgs => TrustedPrivateOp::EnvEmptyArgs,
            EnvOp::Append => TrustedPrivateOp::EnvAppend,
            EnvOp::Count => TrustedPrivateOp::EnvCount,
            EnvOp::At => TrustedPrivateOp::EnvAt,
            EnvOp::Get => TrustedPrivateOp::EnvGet,
            EnvOp::ReadBytes => TrustedPrivateOp::FsReadBytes,
            EnvOp::WriteBytes => TrustedPrivateOp::FsWriteBytes,
            EnvOp::BufferStore => TrustedPrivateOp::BufferStore,
            EnvOp::BufferReserve => TrustedPrivateOp::BufferReserve,
            EnvOp::BufferAppendRange => TrustedPrivateOp::BufferAppendRange,
            EnvOp::BufferCopyWithin => TrustedPrivateOp::BufferCopyWithin,
            EnvOp::ReadText => TrustedPrivateOp::FsReadText,
            EnvOp::WriteText => TrustedPrivateOp::FsWriteText,
            EnvOp::JsonParse => TrustedPrivateOp::JsonParse,
            EnvOp::JsonSerialize => TrustedPrivateOp::JsonSerialize,
            EnvOp::JsonField => TrustedPrivateOp::JsonField,
            EnvOp::JsonAt => TrustedPrivateOp::JsonAt,
            EnvOp::JsonAsString => TrustedPrivateOp::JsonAsString,
            EnvOp::JsonAsInt => TrustedPrivateOp::JsonAsInt,
            EnvOp::JsonAsBool => TrustedPrivateOp::JsonAsBool,
            EnvOp::JsonIsNull => TrustedPrivateOp::JsonIsNull,
            EnvOp::ProcessRun => TrustedPrivateOp::ProcessRun,
            EnvOp::ProcessStdout => TrustedPrivateOp::ProcessStdout,
            EnvOp::ProcessStderr => TrustedPrivateOp::ProcessStderr,
            EnvOp::ProcessStatus => TrustedPrivateOp::ProcessStatus,
            EnvOp::ProcessRunWithLimit => TrustedPrivateOp::ProcessRunWithLimit,
            EnvOp::ProcessRunStreamed => TrustedPrivateOp::ProcessRunStreamed,
            EnvOp::ProcessSpawn => TrustedPrivateOp::ProcessSpawn,
            EnvOp::ProcessPump => TrustedPrivateOp::ProcessPump,
            EnvOp::ProcessStdoutChunk => TrustedPrivateOp::ProcessStdoutChunk,
            EnvOp::ProcessStderrChunk => TrustedPrivateOp::ProcessStderrChunk,
            EnvOp::ProcessCloseStdin => TrustedPrivateOp::ProcessCloseStdin,
            EnvOp::ProcessExited => TrustedPrivateOp::ProcessExited,
            EnvOp::ProcessDone => TrustedPrivateOp::ProcessDone,
            EnvOp::ProcessFinish => TrustedPrivateOp::ProcessFinish,
            EnvOp::ProcessCancel => TrustedPrivateOp::ProcessCancel,
            EnvOp::ProcessStdinClosed => TrustedPrivateOp::ProcessStdinClosed,
        }
    }

    /// Defining wrapper name (private for buffer operations). Intrinsic spellings come
    /// from `trusted().name()`.
    pub const fn name(self) -> &'static str {
        match self {
            EnvOp::Args => "args",
            EnvOp::EmptyArgs => "empty_args",
            EnvOp::Append => "append",
            EnvOp::Count => "count",
            EnvOp::At => "at",
            EnvOp::Get => "get",
            EnvOp::ReadBytes => "read_bytes_with_limit",
            EnvOp::WriteBytes => "write_bytes",
            EnvOp::BufferStore => "buffer_store",
            EnvOp::BufferReserve => "buffer_reserve",
            EnvOp::BufferAppendRange => "buffer_append_range",
            EnvOp::BufferCopyWithin => "buffer_copy_within",
            EnvOp::ReadText => "read_text",
            EnvOp::WriteText => "write_text",
            EnvOp::JsonParse => "parse",
            EnvOp::JsonSerialize => "serialize",
            EnvOp::JsonField => "field",
            EnvOp::JsonAt => "at",
            EnvOp::JsonAsString => "as_string",
            EnvOp::JsonAsInt => "as_int",
            EnvOp::JsonAsBool => "as_bool",
            EnvOp::JsonIsNull => "is_null",
            EnvOp::ProcessRun => "run",
            EnvOp::ProcessStdout => "stdout",
            EnvOp::ProcessStderr => "stderr",
            EnvOp::ProcessStatus => "status",
            EnvOp::ProcessRunWithLimit => "run_with_limit",
            EnvOp::ProcessRunStreamed => "run_streamed",
            EnvOp::ProcessSpawn => "spawn",
            EnvOp::ProcessPump => "pump",
            EnvOp::ProcessStdoutChunk => "stdout_chunk",
            EnvOp::ProcessStderrChunk => "stderr_chunk",
            EnvOp::ProcessCloseStdin => "close_stdin",
            EnvOp::ProcessExited => "exited",
            EnvOp::ProcessDone => "done",
            EnvOp::ProcessFinish => "finish",
            EnvOp::ProcessCancel => "cancel",
            EnvOp::ProcessStdinClosed => "stdin_closed",
        }
    }

    /// Returns the parameter ownership modes in declaration order:
    /// none for `Args`/`EmptyArgs`, `[Mut, Take]` for `Append`,
    /// `[Mut, Read, Read, Read]` for `ProcessPump` and `[Mut]` for
    /// the other mutating child operations (`ProcessCloseStdin`,
    /// `ProcessFinish`, `ProcessCancel`; ADR-031), and all-read
    /// parameters for every other operation, including all eight
    /// JSON operations (ADR-030) and the remaining process
    /// operations.
    pub const fn modes(self) -> &'static [ParamMode] {
        match self {
            EnvOp::ReadBytes => &[ParamMode::Read, ParamMode::Read],
            EnvOp::WriteBytes => &[ParamMode::Read, ParamMode::Read],
            EnvOp::BufferStore => &[ParamMode::Mut, ParamMode::Read, ParamMode::Read],
            EnvOp::BufferReserve => &[ParamMode::Mut, ParamMode::Read],
            EnvOp::BufferAppendRange => &[
                ParamMode::Mut,
                ParamMode::Read,
                ParamMode::Read,
                ParamMode::Read,
            ],
            EnvOp::BufferCopyWithin => &[
                ParamMode::Mut,
                ParamMode::Read,
                ParamMode::Read,
                ParamMode::Read,
            ],
            EnvOp::Args | EnvOp::EmptyArgs => &[],
            EnvOp::Append => &[ParamMode::Mut, ParamMode::Take],
            EnvOp::Count
            | EnvOp::Get
            | EnvOp::ReadText
            | EnvOp::JsonParse
            | EnvOp::JsonSerialize
            | EnvOp::JsonAsString
            | EnvOp::JsonAsInt
            | EnvOp::JsonAsBool
            | EnvOp::JsonIsNull
            | EnvOp::ProcessStdout
            | EnvOp::ProcessStderr
            | EnvOp::ProcessStatus
            | EnvOp::ProcessStdoutChunk
            | EnvOp::ProcessStderrChunk
            | EnvOp::ProcessExited
            | EnvOp::ProcessDone
            | EnvOp::ProcessStdinClosed => &[ParamMode::Read],
            EnvOp::At
            | EnvOp::WriteText
            | EnvOp::JsonField
            | EnvOp::JsonAt
            | EnvOp::ProcessRun
            | EnvOp::ProcessRunStreamed
            | EnvOp::ProcessSpawn => &[ParamMode::Read, ParamMode::Read],
            EnvOp::ProcessRunWithLimit => &[ParamMode::Read, ParamMode::Read, ParamMode::Read],
            EnvOp::ProcessPump => &[
                ParamMode::Mut,
                ParamMode::Read,
                ParamMode::Read,
                ParamMode::Read,
            ],
            EnvOp::ProcessCloseStdin | EnvOp::ProcessFinish | EnvOp::ProcessCancel => {
                &[ParamMode::Mut]
            }
        }
    }

    /// Returns the parameter names in declaration order, parallel to
    /// [`EnvOp::modes`].
    const fn param_names(self) -> &'static [&'static str] {
        match self {
            EnvOp::Args | EnvOp::EmptyArgs => &[],
            EnvOp::Append => &["args", "value"],
            EnvOp::Count => &["args"],
            EnvOp::At => &["args", "index"],
            EnvOp::Get => &["name"],
            EnvOp::ReadBytes => &["path", "max_bytes"],
            EnvOp::WriteBytes => &["path", "data"],
            EnvOp::BufferStore => &["data", "index", "value"],
            EnvOp::BufferReserve => &["data", "additional"],
            EnvOp::BufferAppendRange => &["data", "source", "start", "count"],
            EnvOp::BufferCopyWithin => &["data", "source", "destination", "count"],
            EnvOp::ReadText => &["path"],
            EnvOp::WriteText => &["path", "text"],
            EnvOp::JsonParse => &["text"],
            EnvOp::JsonSerialize => &["value"],
            EnvOp::JsonField => &["value", "key"],
            EnvOp::JsonAt => &["value", "index"],
            EnvOp::JsonAsString | EnvOp::JsonAsInt | EnvOp::JsonAsBool | EnvOp::JsonIsNull => {
                &["value"]
            }
            EnvOp::ProcessRun | EnvOp::ProcessRunStreamed | EnvOp::ProcessSpawn => {
                &["executable", "args"]
            }
            EnvOp::ProcessRunWithLimit => &["executable", "args", "max_bytes"],
            EnvOp::ProcessStdout | EnvOp::ProcessStderr | EnvOp::ProcessStatus => &["output"],
            EnvOp::ProcessPump => &["child", "input", "offset", "timeout_ms"],
            EnvOp::ProcessStdoutChunk
            | EnvOp::ProcessStderrChunk
            | EnvOp::ProcessCloseStdin
            | EnvOp::ProcessExited
            | EnvOp::ProcessDone
            | EnvOp::ProcessFinish
            | EnvOp::ProcessCancel
            | EnvOp::ProcessStdinClosed => &["child"],
        }
    }

    /// Returns this operation's complete signature in canonical form,
    /// keyed at `span`: the same parameters (types, modes and names)
    /// and result the trusted `std.env`/`std.fs`/`std.json`/
    /// `std.process` wrapper declarations must declare exactly, and
    /// the signature the checker projects into the ordinary
    /// function-call path for direct trusted calls.
    pub fn signature(self, span: SourceSpan) -> ExternalFunctionInfo {
        let (params, return_type): (Vec<CanonicalType>, CanonicalType) = match self {
            EnvOp::Args => (
                Vec::new(),
                CanonicalType::Result(
                    Box::new(CanonicalType::Arguments),
                    Box::new(CanonicalType::Os(OsEnum::EnvError)),
                ),
            ),
            EnvOp::EmptyArgs => (Vec::new(), CanonicalType::Arguments),
            EnvOp::Append => (
                vec![
                    CanonicalType::Arguments,
                    CanonicalType::Primitive(Primitive::String),
                ],
                CanonicalType::Primitive(Primitive::Void),
            ),
            EnvOp::Count => (
                vec![CanonicalType::Arguments],
                CanonicalType::Primitive(Primitive::Int),
            ),
            EnvOp::At => (
                vec![
                    CanonicalType::Arguments,
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Option(Box::new(CanonicalType::Primitive(Primitive::String))),
            ),
            EnvOp::Get => (
                vec![CanonicalType::Primitive(Primitive::String)],
                CanonicalType::Result(
                    Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                        Primitive::String,
                    )))),
                    Box::new(CanonicalType::Os(OsEnum::EnvError)),
                ),
            ),
            EnvOp::ReadBytes => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Buffer)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
            ),
            EnvOp::WriteBytes => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Primitive(Primitive::Buffer),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Void)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
            ),
            EnvOp::BufferStore => (
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::U8),
                ],
                CanonicalType::Primitive(Primitive::Void),
            ),
            EnvOp::BufferReserve => (
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Primitive(Primitive::Void),
            ),
            EnvOp::BufferAppendRange => (
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Primitive(Primitive::Void),
            ),
            EnvOp::BufferCopyWithin => (
                vec![
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Primitive(Primitive::Void),
            ),
            EnvOp::ReadText => (
                vec![CanonicalType::Primitive(Primitive::String)],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::String)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
            ),
            EnvOp::WriteText => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Primitive(Primitive::String),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Void)),
                    Box::new(CanonicalType::Os(OsEnum::FileError)),
                ),
            ),
            EnvOp::JsonParse => (
                vec![CanonicalType::Primitive(Primitive::String)],
                CanonicalType::Result(
                    Box::new(CanonicalType::JsonValue),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonSerialize => (
                vec![CanonicalType::JsonValue],
                CanonicalType::Primitive(Primitive::String),
            ),
            EnvOp::JsonField => (
                vec![
                    CanonicalType::JsonValue,
                    CanonicalType::Primitive(Primitive::String),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonAt => (
                vec![
                    CanonicalType::JsonValue,
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonAsString => (
                vec![CanonicalType::JsonValue],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::String)),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonAsInt => (
                vec![CanonicalType::JsonValue],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Int)),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonAsBool => (
                vec![CanonicalType::JsonValue],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Bool)),
                    Box::new(CanonicalType::JsonError),
                ),
            ),
            EnvOp::JsonIsNull => (
                vec![CanonicalType::JsonValue],
                CanonicalType::Primitive(Primitive::Bool),
            ),
            EnvOp::ProcessRun => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::ProcessOutput),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessStdout => (
                vec![CanonicalType::ProcessOutput],
                CanonicalType::Primitive(Primitive::Buffer),
            ),
            EnvOp::ProcessStderr => (
                vec![CanonicalType::ProcessOutput],
                CanonicalType::Primitive(Primitive::Buffer),
            ),
            EnvOp::ProcessStatus => (
                vec![CanonicalType::ProcessOutput],
                CanonicalType::Os(OsEnum::Termination),
            ),
            EnvOp::ProcessRunWithLimit => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Arguments,
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::ProcessOutput),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessRunStreamed => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::ProcessOutput),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessSpawn => (
                vec![
                    CanonicalType::Primitive(Primitive::String),
                    CanonicalType::Arguments,
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Child),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessPump => (
                vec![
                    CanonicalType::Child,
                    CanonicalType::Primitive(Primitive::Buffer),
                    CanonicalType::Primitive(Primitive::Int),
                    CanonicalType::Primitive(Primitive::Int),
                ],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Int)),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessStdoutChunk => (
                vec![CanonicalType::Child],
                CanonicalType::Primitive(Primitive::Buffer),
            ),
            EnvOp::ProcessStderrChunk => (
                vec![CanonicalType::Child],
                CanonicalType::Primitive(Primitive::Buffer),
            ),
            EnvOp::ProcessCloseStdin => (
                vec![CanonicalType::Child],
                CanonicalType::Result(
                    Box::new(CanonicalType::Primitive(Primitive::Void)),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessExited => (
                vec![CanonicalType::Child],
                CanonicalType::Primitive(Primitive::Bool),
            ),
            EnvOp::ProcessDone => (
                vec![CanonicalType::Child],
                CanonicalType::Primitive(Primitive::Bool),
            ),
            EnvOp::ProcessFinish => (
                vec![CanonicalType::Child],
                CanonicalType::Result(
                    Box::new(CanonicalType::Os(OsEnum::Termination)),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessCancel => (
                vec![CanonicalType::Child],
                CanonicalType::Result(
                    Box::new(CanonicalType::Os(OsEnum::Termination)),
                    Box::new(CanonicalType::Os(OsEnum::ProcessError)),
                ),
            ),
            EnvOp::ProcessStdinClosed => (
                vec![CanonicalType::Child],
                CanonicalType::Primitive(Primitive::Bool),
            ),
        };
        ExternalFunctionInfo {
            params,
            param_modes: self.modes().to_vec(),
            param_names: self
                .param_names()
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            return_type,
            span,
        }
    }
}

/// Returns whether `name` is reserved for a built-in or compiler-provided type,
/// sealed owner, compiler enum, or protocol trait.
pub fn is_reserved_type_name(name: &str) -> bool {
    name == "Self"
        || CompilerNominal::lookup(name).is_some()
        || name == "JsonError"
        || os_enum_from_name(name).is_some()
        || is_reserved_sealed_type(name)
        || is_protocol_trait_name(name)
        || CollectionKind::from_name(name).is_some()
        || Primitive::from_name(name).is_some()
}

/// Returns the trusted operation bound to the private source
/// spelling `name`, if any (ADR-029/ADR-030). Dispatch is always by
/// resolved builtin identity at the call sites; this lookup only
/// recovers which operation a builtin symbol denotes.
fn env_op_from_name(name: &str) -> Option<EnvOp> {
    EnvOp::ALL
        .into_iter()
        .find(|op| op.trusted().name() == name)
}

/// Checked metadata for one nominal struct.
#[derive(Clone, Debug, PartialEq)]
pub struct StructInfo {
    /// Source declaration for an interned generic layout.
    pub template: Option<SymbolId>,
    /// Resolved struct symbol.
    pub symbol: SymbolId,
    /// Struct name.
    pub name: String,
    /// Fields in declaration order.
    pub fields: Vec<StructFieldInfo>,
    /// Methods by name.
    pub methods: HashMap<String, MethodInfo>,
    /// Whether the struct declares invariants.
    pub has_invariants: bool,
    /// Whether this is a `resource` declaration (ADR-021): always
    /// move-only, with automatic destruction-hook cleanup.
    pub is_resource: bool,
    /// The resolved `close(mut self)` destruction-hook symbol for a
    /// valid resource declaration; `None` for ordinary structs.
    pub close_symbol: Option<SymbolId>,
    /// Whether all fields are Copy. Always `false` for resources.
    pub copyable: bool,
    /// Collection metadata for compiler-known `List[T]`/`Map[K, V]`/`Set[T]`
    /// specializations; `None` for ordinary structs.
    pub collection: Option<CollectionInfo>,
    /// Target layout.
    pub layout: Layout,
}

/// Checked metadata for one enum payload field (positional, unnamed).
#[derive(Clone, Debug, PartialEq)]
pub struct EnumPayloadFieldInfo {
    /// Checked payload type.
    pub ty: Type,
    /// Absolute byte offset within the enum layout (tag at 0, payload union
    /// after `payload_offset`).
    pub offset: usize,
    /// Payload type declaration span.
    pub span: SourceSpan,
}

/// Checked metadata for one enum variant.
#[derive(Clone, Debug, PartialEq)]
pub struct EnumVariantInfo {
    /// Variant name.
    pub name: String,
    /// Resolved `u32` discriminant (implicit rules applied).
    pub discriminant: u32,
    /// Positional payload fields in declaration order.
    pub payload: Vec<EnumPayloadFieldInfo>,
    /// Variant declaration span.
    pub span: SourceSpan,
}

/// Checked metadata for one nominal enum (P3.06, ADR-012).
#[derive(Clone, Debug, PartialEq)]
pub struct EnumInfo {
    /// Source declaration for a specialized user enum.
    pub template: Option<SymbolId>,
    /// Resolved enum symbol.
    pub symbol: SymbolId,
    /// Enum name.
    pub name: String,
    /// Variants in declaration order.
    pub variants: Vec<EnumVariantInfo>,
    /// Whether every payload field of every variant is Copy.
    pub copyable: bool,
    /// Offset of the payload union after the 4-byte tag at offset 0.
    pub payload_offset: usize,
    /// Physical layout: tag plus payload union, per ADR-012.
    pub layout: Layout,
}

/// Reverse interner facts. Payloads are checker-local and interned before
/// their enclosing specialization; only the projected tree crosses modules.
#[derive(Clone, Copy, Debug)]
enum BuiltinEnum {
    Option(Type),
    Result(Type, Type),
    Nominal(CompilerNominal),
    Os(OsEnum),
    JsonError,
}

/// Checked iterable category of a `for` statement (ADR-041).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForSourceKind {
    /// Integer range `start..end`.
    Range,
    /// Fixed-size array.
    Array,
    /// `List[T]`.
    List,
    /// `Map[K, V]` keys.
    MapKeys,
    /// `Set[T]` keys.
    Set,
    /// Owned `Iterator[E]` value.
    Iterator,
}

/// Checked metadata recorded for a `for` statement source.
#[derive(Clone, Debug, PartialEq)]
pub struct ForSourceInfo {
    /// Resolved iterable category.
    pub kind: ForSourceKind,
    /// Element/key type yielded by the loop.
    pub item: Type,
    /// Resolved `Iterator.next` implementation symbol for iterator loops.
    pub next_method: Option<SymbolId>,
    /// Canonical `Option[item]` return shell for iterator loops.
    pub option_type: Option<Type>,
}

/// Side tables produced by type checking for later HIR lowering.
#[derive(Clone, Debug, Default)]
pub struct TypeInfo {
    generic_calls: HashMap<SourceSpan, Vec<Type>>,
    generic_targets: HashMap<SourceSpan, SymbolId>,
    instances: Vec<GenericInstance>,
    expr_types: Vec<(SourceSpan, Type)>,
    symbol_types: Vec<(SymbolId, Type)>,
    function_returns: Vec<(SymbolId, Type)>,
    function_infos: Vec<(SymbolId, FunctionInfo)>,
    method_infos: Vec<(SymbolId, FunctionInfo)>,
    applications: HashMap<SymbolId, (SymbolId, Vec<Type>)>,
    field_uses: HashMap<SourceSpan, (SymbolId, usize)>,
    entry_methods: HashMap<Type, Vec<String>>,
    structs: Vec<StructInfo>,
    enums: Vec<EnumInfo>,
    /// Symbol -> constructor and index into `enums`, retained at both exits.
    builtin_enums: HashMap<SymbolId, (BuiltinEnum, usize)>,
    collection_calls: Vec<(SourceSpan, CollectionCallInfo)>,
    conversions: HashMap<SourceSpan, crate::IntegerConversion>,
    for_sources: Vec<(SourceSpan, ForSourceInfo)>,
    effective_contracts: HashMap<SymbolId, EffectiveContracts>,
    method_targets: Vec<(SourceSpan, SymbolId)>,
    protocol_functions: Vec<ProtocolPrimitiveFunction>,
    display_targets: Vec<(SourceSpan, SymbolId)>,
    template_display_prints: HashSet<SourceSpan>,
    /// Number of compiler-interned enum and generic instance/parameter
    /// symbols allocated past the resolution symbol
    /// table (P3.08/P3.09, ADR-016). The driver adds this to the
    /// resolution table size when merging modules, so synthetic
    /// symbols never collide with another module's offset symbols.
    synthetic_symbols: usize,
}

impl TypeInfo {
    /// Methods with a unique, visible target from the entry source.
    pub fn entry_methods(&self, receiver: Type) -> &[String] {
        self.entry_methods.get(&receiver).map_or(&[], Vec::as_slice)
    }

    /// Concrete method headers, including the receiver, independent of lookup visibility.
    pub fn method_signatures(&self) -> &[(SymbolId, FunctionInfo)] {
        &self.method_infos
    }

    /// Graph-local interning edges, including arguments absent from the layout.
    pub fn application(&self, symbol: SymbolId) -> Option<&(SymbolId, Vec<Type>)> {
        self.applications.get(&symbol)
    }

    /// Checked declaration types, including fresh bindings in concrete generic bodies.
    pub fn binding_types(&self) -> HashMap<SymbolId, Type> {
        let mut types: HashMap<_, _> = self.symbol_types.iter().copied().collect();
        for instance in &self.instances {
            for &(original, fresh, slot) in &instance.locals {
                let ty = match slot {
                    Some(slot) => instance.resolve(slot),
                    None => types.get(&original).copied(),
                };
                if let Some(ty) = ty {
                    types.insert(fresh, ty);
                }
            }
        }
        types
    }

    /// Resolved field projection, never a lookup by an unqualified field name.
    pub fn field_use(&self, span: SourceSpan) -> Option<(&StructInfo, &StructFieldInfo)> {
        let &(symbol, index) = self.field_uses.get(&span)?;
        let owner = self.struct_by_symbol(symbol)?;
        Some((owner, owner.fields.get(index)?))
    }

    /// Reserved direct target for a checked instantiation request.
    pub fn generic_target(&self, span: SourceSpan) -> Option<SymbolId> {
        self.generic_targets.get(&span).copied()
    }

    /// Unique requests in deterministic first-use order.
    pub fn generic_instances(&self) -> &[GenericInstance] {
        &self.instances
    }

    /// Effective contract of a trait implementation method, when inherited or
    /// refined clauses exist.
    pub fn effective_contracts(&self, symbol: SymbolId) -> Option<&EffectiveContracts> {
        self.effective_contracts.get(&symbol)
    }

    /// Concrete arguments in declaration order for a resolved generic call.
    pub fn generic_arguments(&self, span: SourceSpan) -> Option<&[Type]> {
        self.generic_calls.get(&span).map(Vec::as_slice)
    }

    /// Returns the checked type recorded for an expression span.
    pub fn expr_type(&self, span: SourceSpan) -> Option<Type> {
        self.expr_types
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == span)
            .map(|(_, ty)| *ty)
    }

    /// Synthesized primitive protocol method functions used by HIR lowering.
    pub fn protocol_functions(&self) -> &[ProtocolPrimitiveFunction] {
        &self.protocol_functions
    }

    /// User `Display.to_text` method target recorded for a `print` or
    /// `to_string` call expression.
    /// Checked collection operation call recorded at a call expression span.
    pub fn collection_call(&self, span: SourceSpan) -> Option<&CollectionCallInfo> {
        self.collection_calls
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == span)
            .map(|(_, info)| info)
    }

    /// Collection metadata of a synthetic collection struct symbol.
    pub fn collection_info(&self, symbol: SymbolId) -> Option<&CollectionInfo> {
        self.struct_by_symbol(symbol)
            .and_then(|info| info.collection.as_ref())
    }

    /// Collection metadata for a collection type, if `ty` is one.
    pub fn collection_of(&self, ty: Type) -> Option<&CollectionInfo> {
        match ty {
            Type::Struct(symbol) => self.collection_info(symbol),
            _ => None,
        }
    }

    /// Checked metadata recorded for a `for` statement at `span`.
    pub fn for_source(&self, span: SourceSpan) -> Option<&ForSourceInfo> {
        self.for_sources
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == span)
            .map(|(_, info)| info)
    }

    fn record_for_source(&mut self, span: SourceSpan, info: ForSourceInfo) {
        self.for_sources.push((span, info));
    }

    /// Returns the resolved user `Display.to_text` target at a call span.
    pub fn display_target(&self, span: SourceSpan) -> Option<SymbolId> {
        self.display_targets
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == span)
            .map(|(_, symbol)| *symbol)
    }

    fn mark_template_display_print(&mut self, span: SourceSpan) {
        self.template_display_prints.insert(span);
    }

    /// Returns whether a generic `print(x)` call is the builtin Display
    /// printing form rather than a shadowing user function.
    pub fn is_template_display_print(&self, span: SourceSpan) -> bool {
        self.template_display_prints.contains(&span)
    }

    /// Returns the inferred/declared type of a local, parameter or symbol.
    pub fn symbol_type(&self, symbol: SymbolId) -> Option<Type> {
        self.symbol_types
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == symbol)
            .map(|(_, ty)| *ty)
    }

    /// Returns the declared return type of a function symbol.
    pub fn function_return_type(&self, symbol: SymbolId) -> Option<Type> {
        self.function_returns
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == symbol)
            .map(|(_, ty)| *ty)
    }

    /// Returns checked metadata for all nominal structs in source order.
    pub fn structs(&self) -> &[StructInfo] {
        &self.structs
    }

    /// Ordinary source declarations in checked order, with graph-local symbols.
    pub fn declared_structs(&self) -> impl Iterator<Item = &StructInfo> {
        self.structs.iter().filter(|info| {
            !info.is_resource && info.collection.is_none() && info.template.is_none()
        })
    }

    /// Looks up struct metadata by symbol.
    pub fn struct_by_symbol(&self, symbol: SymbolId) -> Option<&StructInfo> {
        self.structs.iter().find(|info| info.symbol == symbol)
    }

    /// Looks up struct metadata by name.
    pub fn struct_by_name(&self, name: &str) -> Option<&StructInfo> {
        self.structs.iter().find(|info| info.name == name)
    }

    /// Returns checked metadata for all nominal enums in source order.
    pub fn enums(&self) -> &[EnumInfo] {
        &self.enums
    }

    /// Ordinary source enums in checked order. Builtins are identified by
    /// checker provenance, not by names that source declarations may share.
    pub fn declared_enums(&self) -> impl Iterator<Item = &EnumInfo> {
        self.enums
            .iter()
            .filter(|e| e.template.is_none() && !self.builtin_enums.contains_key(&e.symbol))
    }

    /// Compiler Result identities and ordered payloads in checked enum order.
    /// Keep graph-local types even when no portable canonical key exists.
    pub fn result_bindings(&self) -> impl Iterator<Item = (SymbolId, Type, Type)> + '_ {
        self.enums.iter().enumerate().filter_map(|(index, e)| {
            let &(BuiltinEnum::Result(ok, err), i) = self.builtin_enums.get(&e.symbol)? else {
                return None;
            };
            (i == index && e.template.is_none()).then_some((e.symbol, ok, err))
        })
    }

    /// Checker-interned Option symbols and their exact graph-local payloads,
    /// including nominal types without a portable canonical key.
    pub fn option_bindings(&self) -> impl Iterator<Item = (SymbolId, Type)> + '_ {
        self.builtin_enums
            .iter()
            .filter_map(|(&symbol, &(kind, index))| {
                let BuiltinEnum::Option(payload) = kind else {
                    return None;
                };
                let info = self.enums.get(index)?;
                (info.symbol == symbol && info.template.is_none()).then_some((symbol, payload))
            })
    }

    /// Looks up enum metadata by symbol.
    pub fn enum_by_symbol(&self, symbol: SymbolId) -> Option<&EnumInfo> {
        self.enums.iter().find(|info| info.symbol == symbol)
    }

    /// Looks up enum metadata by name.
    pub fn enum_by_name(&self, name: &str) -> Option<&EnumInfo> {
        self.enums.iter().find(|info| info.name == name)
    }

    /// Returns the full synthetic symbol range after resolution, including
    /// enum specializations, generic targets and their fresh formals.
    pub fn synthetic_symbol_count(&self) -> usize {
        self.synthetic_symbols
    }

    /// Returns the semantic (symbol-independent) canonical form of a
    /// type checked in this module, if it has one (ADR-020, P3.23).
    ///
    /// Primitives, fixed arrays of primitives, the compiler-known
    /// enums (`InputError`, the ADR-029 OS enums, the ADR-030
    /// `JsonError` enum, `Option[T]`, `Result[T, E]`, keyed
    /// structurally by kind and recursively canonical payloads) and
    /// the sealed owners (`Arguments`, `ProcessOutput`, the
    /// ADR-030 `JsonValue`, and the ADR-031 `Child`) have
    /// canonical forms; user structs/enums and arrays of them do not,
    /// because their identity is the declaring module's symbol, never
    /// an exporter-local number another checker could reuse. This is
    /// the only form in which an exported signature may cross from a
    /// bundled module into its importer.
    pub fn canonical_type_of(&self, ty: Type) -> Option<CanonicalType> {
        canonical_type_of(ty, self)
    }

    /// Returns the resolved method target for a method call expression span.
    pub fn method_target(&self, call_span: SourceSpan) -> Option<SymbolId> {
        self.method_targets
            .iter()
            .rev()
            .find(|(span, _)| *span == call_span)
            .map(|(_, symbol)| *symbol)
    }

    /// Returns the checked signature recorded for a module-level
    /// function symbol, if any (methods keep their `MethodInfo` and are
    /// not recorded here).
    pub fn function_info(&self, symbol: SymbolId) -> Option<&FunctionInfo> {
        self.function_infos
            .iter()
            .rev()
            .find(|(recorded, _)| *recorded == symbol)
            .map(|(_, info)| info)
    }

    /// Checked signatures for indexing a whole module without repeated scans.
    pub fn function_signatures(&self) -> &[(SymbolId, FunctionInfo)] {
        &self.function_infos
    }

    /// Returns whether `ty` is a resource type (ADR-021): a direct
    /// nominal resource struct. Resources cannot be stored nested, so
    /// no other type form counts.
    pub fn is_resource_type(&self, ty: Type) -> bool {
        matches!(ty, Type::Struct(symbol)
            if self.struct_by_symbol(symbol).is_some_and(|info| info.is_resource))
    }

    /// Returns the destruction-hook symbol of a resource struct, if the
    /// declaration carried a valid `close(mut self)` hook (ADR-021).
    pub fn resource_hook(&self, struct_symbol: SymbolId) -> Option<SymbolId> {
        self.struct_by_symbol(struct_symbol)
            .and_then(|info| info.close_symbol)
    }

    /// Returns whether values of `ty` are trivially Copy in this module.
    /// The sealed `Arguments`/`ProcessOutput`/`JsonValue`/`Child`
    /// owners are never Copy (ADR-029/ADR-030/ADR-031), so every aggregate or
    /// specialization containing one is non-Copy as well.
    pub fn is_copy_type(&self, ty: Type) -> bool {
        match ty {
            Type::Primitive(Primitive::String | Primitive::Buffer) => false,
            Type::Primitive(Primitive::Void) => false,
            Type::Primitive(_) => true,
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => false,
            Type::Struct(symbol) => self
                .struct_by_symbol(symbol)
                .is_some_and(|info| info.copyable),
            Type::Enum(symbol) => self
                .enum_by_symbol(symbol)
                .is_some_and(|info| info.copyable),
            Type::Array { element, .. } => match element {
                ArrayElement::Primitive(Primitive::String | Primitive::Buffer) => false,
                ArrayElement::Primitive(Primitive::Void) => false,
                ArrayElement::Primitive(_) => true,
                ArrayElement::Struct(symbol) => self
                    .struct_by_symbol(symbol)
                    .is_some_and(|info| info.copyable),
            },
            Type::Error => true,
        }
    }

    /// Returns target layout for a type using checked struct layouts.
    pub fn layout_of(&self, ty: Type) -> Option<Layout> {
        ty.layout_with(&|symbol| {
            self.struct_by_symbol(symbol)
                .map(|info| info.layout)
                .or_else(|| self.enum_by_symbol(symbol).map(|info| info.layout))
        })
    }

    /// Returns ownership category using module copyability.
    pub fn ownership_of(&self, ty: Type) -> OwnershipCategory {
        if self.is_copy_type(ty) {
            OwnershipCategory::Copy
        } else {
            OwnershipCategory::Owned
        }
    }

    fn record_expr(&mut self, span: SourceSpan, ty: Type) {
        self.expr_types.push((span, ty));
    }

    fn record_symbol(&mut self, symbol: SymbolId, ty: Type) {
        self.symbol_types.push((symbol, ty));
    }

    fn record_function_return(&mut self, symbol: SymbolId, ty: Type) {
        self.function_returns.push((symbol, ty));
    }

    fn record_method_target(&mut self, span: SourceSpan, symbol: SymbolId) {
        self.method_targets.push((span, symbol));
    }

    fn record_display_target(&mut self, span: SourceSpan, symbol: SymbolId) {
        self.display_targets.push((span, symbol));
    }
}

/// The result of type checking one module.
#[derive(Clone, Debug)]
pub struct TypeCheckResult {
    /// Side tables for HIR lowering.
    pub info: TypeInfo,
    /// Type/name diagnostics (`E2xxx`).
    pub diagnostics: Vec<Diagnostic>,
}

impl TypeCheckResult {
    /// Returns whether any type *error* was reported.
    ///
    /// Warning-severity diagnostics do not make checking fail.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
    }
}

/// Type-checks `module` using its name resolution.
///
/// The function assumes `resolution` was produced from `module`; it is
/// resilient to missing resolution entries for recovery tests. It never runs
/// after resolution errors in the compiler pipeline.
pub fn check_module(module: &Module, resolution: &Resolution) -> TypeCheckResult {
    check_module_with_external(module, resolution, &HashMap::new())
}

/// Type-checks `module` like [`check_module`], additionally giving the
/// checker the checked signatures of imported functions keyed by this
/// module's placeholder symbols (ADR-015; see
/// `yom_resolve::ExternalFunction`). Qualified calls are then checked as
/// ordinary direct calls against those signatures, with the same arity,
/// argument-mode and argument-type diagnostics.
pub fn check_module_with_external(
    module: &Module,
    resolution: &Resolution,
    external: &HashMap<SymbolId, FunctionInfo>,
) -> TypeCheckResult {
    let mut checker = TypeChecker::new(resolution);
    checker.external_signatures = external
        .iter()
        .map(|(symbol, info)| {
            (
                *symbol,
                FunctionSig {
                    params: info.params.clone(),
                    param_modes: info.param_modes.clone(),
                    param_names: info.param_names.clone(),
                    return_type: info.return_type,
                },
            )
        })
        .collect();
    let methods = module.generic_impl_methods();
    checker.check_module(module, &methods);
    checker.project_entry_methods(module.span.file());
    checker.info.applications = checker.nominal_arguments;
    TypeCheckResult {
        info: checker.info,
        diagnostics: checker.diagnostics,
    }
}

/// Type-checks `module` with imported signatures in canonical form
/// (ADR-020, P3.23), plus a pre-materialization list.
///
/// Every canonical type in `materialize` and every imported signature
/// is interned with this checker's own interners *before* the module
/// is checked, so an annotation such as `Result[string, InputError]`
/// in the entry and the imported `read_line` return share one entry
/// specialization symbol, and even an imported-but-unused module's
/// included bodies have a merge target. Placeholder signatures are
/// then checked exactly like local ones.
pub fn check_module_with_external_canonical(
    module: &Module,
    resolution: &Resolution,
    external: &HashMap<SymbolId, ExternalFunctionInfo>,
    materialize: &[(CanonicalType, SourceSpan)],
) -> TypeCheckResult {
    check_module_with_native_results(module, resolution, external, materialize, &[])
}

/// A resolved schema 4 function with the defining declaration projected into
/// this checker's symbol space. No compiler-global nominal is introduced.
pub struct NativeFunctionInfo {
    /// Import placeholder.
    pub symbol: SymbolId,
    /// Ordered read parameters.
    pub inputs: Vec<(String, Primitive)>,
    /// Innermost root payload and number of enclosing options. Nested
    /// record fields use ordinary declaration checking.
    pub success: Type,
    /// Intern outer options in this checker, never in the provider.
    pub options: usize,
    /// Relocated NativeFailure declaration.
    pub failure: SymbolId,
    /// Descriptor diagnostic location.
    pub span: SourceSpan,
}

/// Bind schema 4 error slots to checked declaration symbols in
/// this resolution, not to globally named or exporter-local synthetic types.
pub fn check_module_with_native_results(
    module: &Module,
    resolution: &Resolution,
    external: &HashMap<SymbolId, ExternalFunctionInfo>,
    materialize: &[(CanonicalType, SourceSpan)],
    native: &[NativeFunctionInfo],
) -> TypeCheckResult {
    let mut checker = TypeChecker::new(resolution);
    for (canonical, span) in materialize {
        let _ = checker.materialize_canonical(canonical, *span);
    }
    for (symbol, info) in external {
        let mut params = Vec::with_capacity(info.params.len());
        for param in &info.params {
            params.push(checker.materialize_canonical(param, info.span));
        }
        let return_type = checker.materialize_canonical(&info.return_type, info.span);
        checker.external_signatures.insert(
            *symbol,
            FunctionSig {
                params,
                param_modes: info.param_modes.clone(),
                param_names: info.param_names.clone(),
                return_type,
            },
        );
    }
    for function in native {
        let mut success = function.success;
        for _ in 0..function.options {
            success = checker.intern_option(success, function.span);
        }
        let return_type = checker.intern_result(
            success,
            Type::Struct(function.failure),
            function.span,
        );
        checker.external_signatures.insert(
            function.symbol,
            FunctionSig {
                params: function
                    .inputs
                    .iter()
                    .map(|(_, p)| Type::Primitive(*p))
                    .collect(),
                param_modes: vec![ParamMode::Read; function.inputs.len()],
                param_names: function
                    .inputs
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect(),
                return_type,
            },
        );
    }
    let methods = module.generic_impl_methods();
    checker.check_module(module, &methods);
    checker.project_entry_methods(module.span.file());
    checker.info.applications = checker.nominal_arguments;
    TypeCheckResult {
        info: checker.info,
        diagnostics: checker.diagnostics,
    }
}

/// One declared struct field, identified by its struct symbol and field index.
type DefaultField = (SymbolId, usize);

/// ADR-007 expansion budgets: expression nodes along one expanded path, and
/// introduced expression nodes across the whole module.
const MAX_DEFAULT_EXPANSION_PATH: usize = 128;
const MAX_DEFAULT_EXPANSION_NODES: usize = 100_000;

/// Per-field expanded `(size, path)` costs, each capped just above its budget
/// so arithmetic saturates instead of growing with the expanded tree.
type DefaultCosts = HashMap<DefaultField, (usize, usize)>;

/// Field names and default presence by struct symbol, in declaration order.
/// Built once per validation so lazy selection scans names without touching
/// checker state while an explicit traversal stack is live.
type DefaultFieldTables = HashMap<SymbolId, Vec<(String, bool)>>;

fn cap_expansion_size(value: usize) -> usize {
    value.min(MAX_DEFAULT_EXPANSION_NODES + 1)
}

fn cap_expansion_path(value: usize) -> usize {
    value.min(MAX_DEFAULT_EXPANSION_PATH + 1)
}

fn add_expansion_size(left: usize, right: usize) -> usize {
    cap_expansion_size(left.saturating_add(right))
}

/// One struct-literal occurrence in a default expression, flattened without
/// expanding its omitted fields. Explicit names are the field names written
/// in the literal (input-sized); omitted fields are scanned lazily later.
#[derive(Clone)]
struct SelectEvent {
    symbol: SymbolId,
    span: SourceSpan,
    explicit: Vec<String>,
}

/// Resumable scan of one literal's omitted fields during an iterative
/// default-graph traversal. Only the next field index is retained; the
/// omitted list itself is never materialized.
struct OmittedScan {
    symbol: SymbolId,
    span: SourceSpan,
    next_field: usize,
    explicit: HashSet<String>,
}

/// One explicit-stack frame for iterative default-graph traversal. Events
/// are flattened occurrences, so resuming a frame never rescans its
/// expression and never clones an adjacency list.
struct DefaultFrame {
    node: DefaultField,
    events: Vec<SelectEvent>,
    event_index: usize,
    omitted: Option<OmittedScan>,
}

#[derive(Clone, Debug)]
struct FunctionSig {
    params: Vec<Type>,
    /// Ownership mode per parameter (receiver first for methods).
    param_modes: Vec<ParamMode>,
    /// Parameter names parallel to `params`, for diagnostics.
    param_names: Vec<String>,
    return_type: Type,
}

struct TypeChecker<'a, 'm> {
    nominal_uses: HashMap<SourceSpan, Type>,
    generics: HashMap<SymbolId, generics::Signature<'m>>,
    instance_symbols: HashMap<(SymbolId, Vec<Type>), SymbolId>,
    resolution: &'a Resolution,
    info: TypeInfo,
    diagnostics: Vec<Diagnostic>,
    signatures: HashMap<SymbolId, FunctionSig>,
    /// Checked signatures of imported functions by this module's
    /// placeholder symbol (ADR-015).
    external_signatures: HashMap<SymbolId, FunctionSig>,
    /// Resolved identities of same-module free functions eligible as
    /// checked predicate helpers (P3.19, ADR-024 section C), computed
    /// from the resolved declarations before any contract, invariant
    /// or selected default in a predicate is checked. Eligibility is
    /// by symbol identity only (never spelling or an annotation), and
    /// imported functions are never members.
    predicate_helpers: HashSet<SymbolId>,
    struct_symbols: HashMap<String, SymbolId>,
    struct_templates: HashMap<SymbolId, &'m yom_ast::StructDecl>,
    enum_templates: HashMap<SymbolId, (&'m yom_ast::EnumDecl, Vec<u32>)>,
    trait_symbols: HashMap<String, SymbolId>,
    trait_declarations: HashMap<SymbolId, TraitDecl>,
    protocol_traits: HashMap<SymbolId, protocols::Protocol>,
    protocol_symbols: HashMap<protocols::Protocol, SymbolId>,
    protocol_function_symbols: HashMap<(protocols::Protocol, Type, ProtocolPrimitiveOp), SymbolId>,
    trait_method_types: HashMap<SourceSpan, (Vec<Type>, Type)>,
    invalid_trait_methods: HashSet<SourceSpan>,
    /// Primitive and enum receivers have no inherent struct method table.
    non_struct_methods: HashMap<Type, HashMap<String, MethodInfo>>,
    /// Trait-provided methods by concrete receiver and name, for import visibility.
    trait_method_candidates: HashMap<(Type, String), Vec<(SymbolId, MethodInfo)>>,
    /// Imported module paths by source file, for concrete trait lookup scope.
    file_imports: HashMap<SourceId, HashSet<String>>,
    ambiguous_methods: HashSet<(Type, String)>,
    /// Checked trait implementation headers for generic bound satisfaction.
    trait_implementations: Vec<TraitImplementationRecord>,
    generic_impls: Vec<generics::ImplHeader<'m>>,
    generic_overlap_headers: Vec<generics::ImplHeader<'m>>,
    rejected_impl_spans: Vec<SourceSpan>,
    impl_proof: generics::ImplProof,
    /// Concrete trait implementation methods for bound-driven dispatch.
    trait_method_symbols: HashMap<TraitMethodKey, SymbolId>,
    /// First source span for each nominal specialization (for deferred bounds).
    nominal_instance_spans: HashMap<(SymbolId, Vec<Type>), SourceSpan>,
    /// Receiver modes of trait methods called through bounded type parameters.
    template_method_receivers: HashMap<(SourceSpan, String), yom_ast::ReceiverMode>,
    nominal_instances: HashMap<(SymbolId, Vec<Type>), SymbolId>,
    nominal_arguments: HashMap<SymbolId, (SymbolId, Vec<Type>)>,
    // During declaration resolution, fields may refer to incomplete types.
    // Drain these instances into the ordinary by-value layout graph.
    pending_structs: Option<Vec<(SymbolId, SymbolId, Vec<Type>)>>,
    enum_symbols: HashMap<String, SymbolId>,
    /// Symbols of all `resource` declarations in this module (ADR-021),
    /// collected before any field/payload type is resolved so forward
    /// references are covered.
    resource_symbols: HashSet<SymbolId>,
    /// Symbols of each resource's first `close` method (the potential
    /// destruction hook), collected up front by resolved identity so
    /// explicit calls can be rejected wherever they appear (ADR-021).
    resource_hook_symbols: HashSet<SymbolId>,
    /// Borrowed field default expressions by struct symbol, parallel to
    /// declaration order, collected up front so predicate purity can
    /// inspect defaults selected by struct literals regardless of
    /// declaration order.
    field_defaults: HashMap<SymbolId, Vec<Option<&'m Expr>>>,
    local_types: HashMap<SymbolId, Type>,
    /// Ownership mode of the current function's parameters/receiver by
    /// symbol (P3.01). Used to tell an owned `take` parameter from a
    /// borrowed read/`mut` one when a value is moved or mutated through.
    current_param_modes: HashMap<SymbolId, ParamMode>,
    symbolic_roots: HashSet<SymbolId>,
    /// Template field projections whose concrete type depends on a parameter.
    symbolic_projections: HashSet<SourceSpan>,
    /// Resolved symbols introduced by `with` bindings in the current
    /// function (P3.12, ADR-023). A use resolving to one of these
    /// symbols is a whole-owner use of a scoped owner, which the
    /// checker rejects at the transfer sites before lowering; uses
    /// resolving to any other symbol (an outer or inner binding of
    /// the same spelling) are unaffected. Cleared per function in
    /// `begin_context`.
    scoped_symbols: HashSet<SymbolId>,
    /// `for` loop bindings in the current function and their access/root
    /// metadata (ADR-041).
    loop_bindings: HashMap<SymbolId, LoopBindingInfo>,
    /// Active borrowed iteration roots used to reject conflicting accesses.
    active_loop_borrows: Vec<ActiveLoopBorrow>,
    current_return: Type,
    loop_depth: usize,
    current_self_struct: Option<SymbolId>,
    in_ensures: bool,
    /// Set when default-expansion validation fails (cycle or ADR-007
    /// budget). Recursive consumers that follow selected defaults, such as
    /// predicate purity inspection, are then skipped fail-closed: the
    /// module is already rejected with `E2017` and never reaches lowering.
    default_expansion_rejected: bool,
    /// `(mutation span, root)` pairs already reported as `E2021`, so the
    /// same conflict reached through overlapping walks (later-sibling and
    /// call-boundary checks) is diagnosed once, not cascaded.
    reported_borrow_conflicts: HashSet<(SourceSpan, SymbolId)>,
    /// Nominal display names by symbol, including interned `Option[T]`
    /// and `Result[T, E]` specializations (P3.08/P3.09), for readable
    /// synthetic enum names.
    nominal_names: HashMap<SymbolId, String>,
    /// Payload variants of interned `Option[T]`/`Result[T, E]`
    /// specializations by synthetic symbol, merged into the layout
    /// pass before it runs.
    synthetic_enum_payloads: HashMap<SymbolId, Vec<Vec<Type>>>,
    /// Canonical payload type -> interned specialization symbol.
    option_intern: HashMap<Type, SymbolId>,
    /// Canonical ordered payload pair -> interned `Result[T, E]`
    /// specialization symbol. Order matters: `Result[int, string]`
    /// and `Result[string, int]` are distinct specializations.
    result_intern: HashMap<(Type, Type), SymbolId>,
    /// One symbol per compiler-defined unit enum, interned on demand.
    nominal_symbols: HashMap<CompilerNominal, SymbolId>,
    /// The compiler-provided OS enum symbols (ADR-029), each interned
    /// on demand like `InputError` above; at most one symbol per
    /// [`OsEnum`] identity in this checker.
    os_enum_symbols: HashMap<OsEnum, SymbolId>,
    /// The one compiler-provided `JsonError` enum symbol (ADR-030),
    /// interned on demand like `InputError` above.
    json_error_symbol: Option<SymbolId>,
    /// Interned concrete collection specializations by kind and arguments.
    collection_intern: HashMap<(CollectionKind, Vec<Type>), SymbolId>,
    /// Collection specializations whose key bound awaits post-impl validation.
    pending_collection_bounds: Vec<(CollectionInfo, SourceSpan)>,
    /// First synthetic symbol index (the resolution table size).
    synthetic_base: usize,
    /// Next synthetic symbol index to allocate.
    next_synthetic: usize,
}

/// Type-parameter and `Self` substitution context for one signature or body.
#[derive(Clone, Copy)]
struct TypeBindings<'a> {
    self_type: Option<Type>,
    params: &'a [Ident],
    args: &'a [Type],
    validate_only: bool,
}

impl TypeBindings<'_> {
    fn plain() -> Self {
        Self {
            self_type: None,
            params: &[],
            args: &[],
            validate_only: false,
        }
    }
}

/// One checked trait implementation header used to satisfy generic bounds.
#[derive(Clone, Debug)]
struct TraitImplementationRecord {
    trait_symbol: SymbolId,
    trait_args: Vec<Type>,
    target: Type,
}

/// Identity of one concrete trait implementation method for bound dispatch.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TraitMethodKey {
    trait_symbol: SymbolId,
    trait_args: Vec<Type>,
    target: Type,
    method: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopBindingAccess {
    Read,
    Mut,
    Owned,
}

#[derive(Clone, Debug)]
struct LoopBindingInfo {
    access: LoopBindingAccess,
    copy: bool,
}

#[derive(Clone, Debug)]
struct ActiveLoopBorrow {
    root: SymbolId,
    exclusive: bool,
    binding: String,
    span: SourceSpan,
}

impl<'a, 'm> TypeChecker<'a, 'm> {
    fn new(resolution: &'a Resolution) -> Self {
        Self {
            resolution,
            info: TypeInfo::default(),
            diagnostics: Vec::new(),
            nominal_uses: resolution
                .names()
                .iter()
                .filter_map(|name| {
                    let ty = match resolution.symbols().get(name.symbol)?.kind {
                        SymbolKind::Struct => Type::Struct(name.symbol),
                        SymbolKind::Enum => Type::Enum(name.symbol),
                        _ => return None,
                    };
                    Some((name.span, ty))
                })
                .collect(),
            signatures: HashMap::new(),
            generics: HashMap::new(),
            instance_symbols: HashMap::new(),
            external_signatures: HashMap::new(),
            predicate_helpers: HashSet::new(),
            struct_symbols: HashMap::new(),
            struct_templates: HashMap::new(),
            enum_templates: HashMap::new(),
            trait_symbols: HashMap::new(),
            trait_declarations: HashMap::new(),
            protocol_traits: HashMap::new(),
            protocol_symbols: HashMap::new(),
            protocol_function_symbols: HashMap::new(),
            trait_method_types: HashMap::new(),
            invalid_trait_methods: HashSet::new(),
            non_struct_methods: HashMap::new(),
            trait_method_candidates: HashMap::new(),
            file_imports: HashMap::new(),
            ambiguous_methods: HashSet::new(),
            trait_implementations: Vec::new(),
            generic_impls: Vec::new(),
            generic_overlap_headers: Vec::new(),
            rejected_impl_spans: Vec::new(),
            impl_proof: generics::ImplProof::default(),
            trait_method_symbols: HashMap::new(),
            nominal_instance_spans: HashMap::new(),
            template_method_receivers: HashMap::new(),
            nominal_instances: HashMap::new(),
            nominal_arguments: HashMap::new(),
            pending_structs: Some(Vec::new()),
            enum_symbols: HashMap::new(),
            resource_symbols: HashSet::new(),
            resource_hook_symbols: HashSet::new(),
            field_defaults: HashMap::new(),
            local_types: HashMap::new(),
            current_param_modes: HashMap::new(),
            symbolic_roots: HashSet::new(),
            symbolic_projections: HashSet::new(),
            scoped_symbols: HashSet::new(),
            loop_bindings: HashMap::new(),
            active_loop_borrows: Vec::new(),
            current_return: Type::void(),
            loop_depth: 0,
            current_self_struct: None,
            in_ensures: false,
            default_expansion_rejected: false,
            reported_borrow_conflicts: HashSet::new(),
            nominal_names: HashMap::new(),
            synthetic_enum_payloads: HashMap::new(),
            option_intern: HashMap::new(),
            result_intern: HashMap::new(),
            nominal_symbols: HashMap::new(),
            os_enum_symbols: HashMap::new(),
            json_error_symbol: None,
            collection_intern: HashMap::new(),
            pending_collection_bounds: Vec::new(),
            synthetic_base: resolution.symbols().len(),
            next_synthetic: resolution.symbols().len(),
        }
    }

    fn error(&mut self, code: DiagnosticCode, message: impl Into<String>, span: SourceSpan) {
        self.diagnostics
            .push(Diagnostic::error(code, message).with_span(span));
    }

    /// Returns whether `ty` is directly a resource struct type (ADR-021).
    fn is_resource_ty(&self, ty: Type) -> bool {
        match ty {
            Type::Struct(symbol) => self.resource_symbols.contains(&symbol),
            _ => false,
        }
    }

    /// Returns whether `ty` is `Child` or contains it transitively
    /// through struct fields, enum payloads (including interned
    /// `Option[T]`/`Result[T, E]` specializations) or array
    /// elements (ADR-031). `Child` is sealed, movable and never
    /// cloneable, so a `clone(...)` of any such type would
    /// duplicate the single child owner. Nominal cycles stop at
    /// the already-visited symbol.
    fn type_contains_child(&self, ty: Type) -> bool {
        fn contains(
            checker: &TypeChecker<'_, '_>,
            ty: Type,
            visiting: &mut HashSet<(u8, SymbolId)>,
        ) -> bool {
            match ty {
                Type::Child => true,
                Type::Primitive(_)
                | Type::Arguments
                | Type::ProcessOutput
                | Type::JsonValue
                | Type::Error => false,
                Type::Array { element, .. } => contains(checker, element.to_type(), visiting),
                Type::Struct(symbol) => {
                    if !visiting.insert((0, symbol)) {
                        return false;
                    }
                    let found = checker.info.struct_by_symbol(symbol).is_some_and(|info| {
                        info.collection.as_ref().is_some_and(|collection| {
                            collection
                                .arguments
                                .iter()
                                .any(|argument| contains(checker, *argument, visiting))
                        }) || info
                            .fields
                            .iter()
                            .any(|field| contains(checker, field.ty, visiting))
                    });
                    visiting.remove(&(0, symbol));
                    found
                }
                Type::Enum(symbol) => {
                    if !visiting.insert((1, symbol)) {
                        return false;
                    }
                    let found = if let Some(payload) = checker.option_payload(symbol) {
                        contains(checker, payload, visiting)
                    } else if let Some((ok_ty, err_ty)) = checker.result_pair(symbol) {
                        contains(checker, ok_ty, visiting) || contains(checker, err_ty, visiting)
                    } else if let Some(variants) = checker.synthetic_enum_payloads.get(&symbol) {
                        variants
                            .iter()
                            .flatten()
                            .any(|payload| contains(checker, *payload, visiting))
                    } else {
                        checker.info.enum_by_symbol(symbol).is_some_and(|info| {
                            info.variants
                                .iter()
                                .flat_map(|variant| variant.payload.iter())
                                .any(|field| contains(checker, field.ty, visiting))
                        })
                    };
                    visiting.remove(&(1, symbol));
                    found
                }
            }
        }
        contains(self, ty, &mut HashSet::new())
    }

    /// Reports `E2026` and returns `true` when `ty` is a resource type
    /// being stored nested (ADR-021 round 1: inference-formed storage
    /// — `Option.Some(t)`, `[t]`, `[t; n]` — is guarded at exactly the
    /// same sites as annotated storage, so no synthesized `Option` /
    /// array type containing a resource ever reaches later passes).
    fn reject_resource_storage(&mut self, ty: Type, span: SourceSpan, context: &str) -> bool {
        if self.is_resource_ty(ty) {
            self.error_resource_storage(ty, span, context);
            true
        } else {
            false
        }
    }

    /// Reports `E2026` for a nested-storage use of a resource type
    /// (ADR-021) at `span`, naming the storage context.
    fn error_resource_storage(&mut self, ty: Type, span: SourceSpan, context: &str) {
        // Field/payload storage is diagnosed before `StructInfo`
        // metadata exists, so `display_type` can leak the internal
        // `struct#sym#N` fallback; the early nominal table (populated
        // from the declarations before any field type resolves,
        // forward references included) always names the resource.
        let ty_display = self.display_with_nominal(ty);
        self.error(
            DiagnosticCode::INVALID_RESOURCE,
            format!(
                "resource `{ty_display}` cannot be stored in {context}; \
                 resources are direct owners only — borrow the value to read it \
                 or move it to transfer ownership"
            ),
            span,
        );
    }

    /// Returns the source name and span when `expr` is (through any
    /// explicit `mut`/`move` argument wrapper) a plain name resolving
    /// to a `with`-scoped symbol of the current function (P3.12,
    /// ADR-023). Parenthesised names need no unwrapping here: the
    /// parser returns the inner expression directly. Identity is by
    /// resolved symbol, never by spelling, so an outer or inner
    /// binding that merely shares the scoped binding's name is not
    /// matched.
    fn scoped_name(&self, expr: &Expr) -> Option<(String, SourceSpan)> {
        let operand = unwrap_argument(expr);
        let ExprKind::Name(ident) = &operand.kind else {
            return None;
        };
        let symbol = self.resolution.symbol_at(ident.span)?;
        self.scoped_symbols
            .contains(&symbol)
            .then(|| (ident.name.clone(), ident.span))
    }

    /// Reports `E2026` for a whole-owner transfer of a scoped (`with`)
    /// resource (P3.12, ADR-023) at `span`. `action` is the full
    /// clause before the semicolon, naming the binding and the move;
    /// the advice always offers borrowing to read or an ordinary
    /// owner instead.
    fn error_scoped_transfer(&mut self, action: String, span: SourceSpan) {
        self.error(
            DiagnosticCode::INVALID_RESOURCE,
            format!(
                "cannot {action}; a `with` owner cannot be moved or \
                 replaced — borrow it to read it, or use an ordinary \
                 owner instead"
            ),
            span,
        );
    }

    /// Returns the source name and span when `expr` (through any
    /// explicit `mut`/`move` wrapper) is a plain name of a borrowed
    /// parameter or receiver — read or `mut`, `self` included —
    /// which cannot be acquired by a `with` binding (P3.12,
    /// ADR-023). A `take` parameter owns its value and is a legal
    /// acquisition source, as is any ordinary local.
    fn borrowed_acquisition_source(&self, expr: &Expr) -> Option<(String, SourceSpan)> {
        let operand = unwrap_argument(expr);
        let ExprKind::Name(ident) = &operand.kind else {
            return None;
        };
        let symbol = self.resolution.symbol_at(ident.span)?;
        let info = self.resolution.symbols().get(symbol)?;
        if info.kind == SymbolKind::Parameter && self.param_mode_of(symbol) != ParamMode::Take {
            Some((ident.name.clone(), ident.span))
        } else {
            None
        }
    }

    /// Rejects a struct or enum declaration whose name is a built-in
    /// type name (ADR-014, `E2023`).
    ///
    /// [`Primitive::from_name`] is the single authority for which
    /// spellings are built-in types, including the sized numeric types,
    /// `buffer` and `void`. Only type *declarations* are protected: a
    /// field, method or local with a primitive name stays legal and is
    /// never diagnosed here. The declaration is still registered by
    /// the caller for recovery, but the module is rejected, so the
    /// pipeline never lowers it.
    fn reject_builtin_type_name(&mut self, name: &Ident) {
        // `InputError` is likewise reserved against type declarations
        // (ADR-020): it names the one compiler-provided enum, so a
        // struct/enum declaration of that name is `E2023` before any
        // ordinary type lookup could be shadowed by it. Fields,
        // methods, locals and functions keep their ordinary meaning.
        // The four OS enums, the sealed-owner names
        // `Arguments` / `ProcessOutput`, and the ADR-030 names
        // `JsonValue` / `JsonError` are reserved the same way
        // (ADR-029/ADR-030): existing programs declaring such types
        // must rename them.
        if name.name == "Self"
            || CompilerNominal::lookup(&name.name).is_some()
            || name.name == "JsonError"
            || os_enum_from_name(&name.name).is_some()
            || is_reserved_sealed_type(&name.name)
            || is_protocol_trait_name(&name.name)
            || CollectionKind::from_name(&name.name).is_some()
        {
            self.error(
                DiagnosticCode::BUILTIN_TYPE_REDEFINED,
                format!(
                    "`{}` is a compiler-provided type name and cannot be redefined; \
                     choose a distinct type name for this declaration",
                    name.name
                ),
                name.span,
            );
        }
        if Primitive::from_name(&name.name).is_some() {
            self.error(
                DiagnosticCode::BUILTIN_TYPE_REDEFINED,
                format!(
                    "`{}` is a built-in type name and cannot be redefined; \
                     choose a distinct type name for this declaration",
                    name.name
                ),
                name.span,
            );
        }
    }

    fn project_entry_methods(&mut self, caller: SourceId) {
        let mut visible = HashMap::<Type, Vec<String>>::new();
        for owner in &self.info.structs {
            let ty = Type::Struct(owner.symbol);
            for (name, method) in &owner.methods {
                let key = (ty, name.clone());
                if owner.close_symbol != Some(method.symbol)
                    && !self.trait_method_candidates.contains_key(&key)
                    && !self.ambiguous_methods.contains(&key)
                {
                    visible.entry(ty).or_default().push(name.clone());
                }
            }
        }
        for ((ty, name), candidates) in &self.trait_method_candidates {
            if candidates
                .iter()
                .filter(|(id, _)| self.trait_visible_to(*id, caller))
                .take(2)
                .count()
                == 1
            {
                visible.entry(*ty).or_default().push(name.clone());
            }
        }
        self.info.entry_methods = visible;
    }

    fn check_module(&mut self, module: &'m Module, methods: &'m [Function]) {
        for import in &module.imports {
            let path = import
                .path
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
                .join(".");
            self.file_imports
                .entry(import.span.file())
                .or_default()
                .insert(path);
        }
        for structure in &module.structs {
            self.reject_builtin_type_name(&structure.name);
            if let Some(symbol) = self.resolution.symbol_at(structure.name.span) {
                self.struct_symbols
                    .insert(structure.name.name.clone(), symbol);
                if !structure.type_params.is_empty() {
                    self.struct_templates.insert(symbol, structure);
                    self.check_struct_template(structure);
                    continue;
                }
                if structure.is_resource {
                    self.resource_symbols.insert(symbol);
                    // The first `close` method is the potential hook
                    // (ADR-021); record it now so explicit calls are
                    // rejected by identity even before signatures are
                    // declared. Later duplicates stay ordinary methods
                    // for signature purposes and are reported E2017.
                    if let Some(method) = structure
                        .methods
                        .iter()
                        .find(|method| method.name.name == "close")
                        && let Some(hook) = self.resolution.symbol_at(method.name.span)
                    {
                        self.resource_hook_symbols.insert(hook);
                    }
                }
                self.field_defaults.insert(
                    symbol,
                    structure
                        .fields
                        .iter()
                        .map(|field| field.default.as_ref())
                        .collect(),
                );
            }
        }
        for enumeration in &module.enums {
            self.reject_builtin_type_name(&enumeration.name);
            if let Some(symbol) = self.resolution.symbol_at(enumeration.name.span) {
                self.enum_symbols
                    .insert(enumeration.name.name.clone(), symbol);
                if !enumeration.type_params.is_empty() {
                    // Signatures and traits may refer to generic enums before
                    // the layout pass computes their discriminants.
                    self.enum_templates
                        .insert(symbol, (enumeration, Vec::new()));
                }
            }
        }
        for declaration in &module.traits {
            if let Some(symbol) = self.resolution.symbol_at(declaration.name.span) {
                self.trait_symbols
                    .insert(declaration.name.name.clone(), symbol);
                self.trait_declarations.insert(symbol, declaration.clone());
            }
        }
        // A cyclic declaration graph can produce infinitely many distinct
        // substitutions (Loop[T] extends Loop[Option[T]]).
        if self.report_supertrait_cycles(module) {
            return;
        }
        // Display names are available before trait signatures and any
        // field/payload types resolve, so diagnostics always show user names.
        for (name, symbol) in &self.struct_symbols {
            self.nominal_names.insert(*symbol, name.clone());
        }
        for (name, symbol) in &self.enum_symbols {
            self.nominal_names.insert(*symbol, name.clone());
        }
        self.check_nominal_layouts_and_bodies(module, methods);
    }

    fn resolve_fields(&mut self, module: &Module) -> HashMap<SymbolId, Vec<Type>> {
        let mut field_types_by_symbol = HashMap::new();
        for structure in &module.structs {
            if !structure.type_params.is_empty() {
                continue;
            }
            let Some(symbol) = self.resolution.symbol_at(structure.name.span) else {
                continue;
            };
            let mut seen_fields = HashSet::new();
            let mut field_types = Vec::with_capacity(structure.fields.len());
            for field in &structure.fields {
                if !seen_fields.insert(field.name.name.clone()) {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "duplicate field `{}` in struct `{}`",
                            field.name.name, structure.name.name
                        ),
                        field.name.span,
                    );
                }
                let ty = self.resolve_type(&field.ty, false);
                if self.is_resource_ty(ty) {
                    self.error_resource_storage(
                        ty,
                        field.ty.span,
                        &format!(
                            "field `{}` of struct `{}`",
                            field.name.name, structure.name.name
                        ),
                    );
                }
                field_types.push(ty);
            }
            field_types_by_symbol.insert(symbol, field_types);
        }
        field_types_by_symbol
    }

    fn check_nominal_layouts_and_bodies(&mut self, module: &'m Module, methods: &'m [Function]) {
        // Enum payload types per symbol (per variant, in declaration
        // order) plus discriminant resolution (ADR-012): implicit values
        // start at 0 and increment by one; explicit values must fit the
        // `u32` discriminant type and be unique within the enum.
        let mut enum_payloads_by_symbol: HashMap<SymbolId, Vec<Vec<Type>>> = HashMap::new();
        let mut enum_discriminants_by_symbol: HashMap<SymbolId, Vec<u32>> = HashMap::new();
        for enumeration in &module.enums {
            let Some(symbol) = self.resolution.symbol_at(enumeration.name.span) else {
                continue;
            };
            if enumeration.variants.is_empty() {
                self.error(
                    DiagnosticCode::ENUM_ERROR,
                    format!("enum `{}` has no variants", enumeration.name.name),
                    enumeration.name.span,
                );
            }
            let mut seen_variants: HashSet<String> = HashSet::new();
            let mut seen_discriminants: HashMap<u32, String> = HashMap::new();
            let mut previous: Option<u32> = None;
            let mut discriminants = Vec::with_capacity(enumeration.variants.len());
            for variant in &enumeration.variants {
                if !seen_variants.insert(variant.name.name.clone()) {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "duplicate variant `{}` in enum `{}`",
                            variant.name.name, enumeration.name.name
                        ),
                        variant.name.span,
                    );
                }
                let (discriminant, valid) = match variant.discriminant {
                    Some(raw) if raw > u32::MAX as u128 => {
                        self.error(
                            DiagnosticCode::ENUM_ERROR,
                            format!(
                                "discriminant {raw} of variant `{}` is out of range for the enum discriminant type (0..=4294967295)",
                                variant.name.name
                            ),
                            variant.discriminant_span.unwrap_or(variant.name.span),
                        );
                        (u32::MAX, false)
                    }
                    Some(raw) => (raw as u32, true),
                    None => match previous {
                        None => (0, true),
                        Some(prev) if prev == u32::MAX => {
                            self.error(
                                DiagnosticCode::ENUM_ERROR,
                                format!(
                                    "implicit discriminant of variant `{}` overflows the enum discriminant type (0..=4294967295)",
                                    variant.name.name
                                ),
                                variant.name.span,
                            );
                            (u32::MAX, false)
                        }
                        Some(prev) => (prev + 1, true),
                    },
                };
                if valid {
                    if let Some(earlier) = seen_discriminants.get(&discriminant) {
                        self.error(
                            DiagnosticCode::ENUM_ERROR,
                            format!(
                                "duplicate discriminant {discriminant} in enum `{}`: variant `{}` repeats `{earlier}`",
                                enumeration.name.name, variant.name.name
                            ),
                            variant.name.span,
                        );
                    } else {
                        seen_discriminants.insert(discriminant, variant.name.name.clone());
                    }
                    previous = Some(discriminant);
                }
                discriminants.push(discriminant);
            }
            if enumeration.type_params.is_empty() {
                enum_discriminants_by_symbol.insert(symbol, discriminants);
            } else {
                self.check_enum_template(enumeration);
                self.enum_templates
                    .insert(symbol, (enumeration, discriminants));
            }
        }
        let mut field_types_by_symbol = self.resolve_fields(module);
        for enumeration in &module.enums {
            let Some(symbol) = self.resolution.symbol_at(enumeration.name.span) else {
                continue;
            };
            if !enumeration.type_params.is_empty() {
                continue;
            }
            let mut payloads = Vec::with_capacity(enumeration.variants.len());
            for variant in &enumeration.variants {
                let mut variant_payload = Vec::with_capacity(variant.payload.len());
                for payload_ty in &variant.payload {
                    let payload = self.resolve_type(payload_ty, false);
                    if self.is_resource_ty(payload) {
                        self.error_resource_storage(
                            payload,
                            payload_ty.span,
                            &format!(
                                "payload of variant `{}` in enum `{}`",
                                variant.name.name, enumeration.name.name
                            ),
                        );
                    }
                    variant_payload.push(payload);
                }
                payloads.push(variant_payload);
            }
            enum_payloads_by_symbol.insert(symbol, payloads);
        }
        // Specializations interned while resolving field/payload types
        // above participate in the layout pass exactly like declared
        // enums, so recursive layouts through them are detected here.
        enum_payloads_by_symbol.extend(self.synthetic_enum_payloads.clone());
        let mut nominal_names: HashMap<SymbolId, String> = HashMap::new();
        for (name, symbol) in &self.struct_symbols {
            nominal_names.insert(*symbol, name.clone());
        }
        for (name, symbol) in &self.enum_symbols {
            nominal_names.insert(*symbol, name.clone());
        }
        for (symbol, name) in &self.nominal_names {
            nominal_names.entry(*symbol).or_insert_with(|| name.clone());
        }
        let mut layout_cache: HashMap<SymbolId, (Layout, bool)> = HashMap::new();
        let collection_symbols: HashSet<SymbolId> = self
            .info
            .structs
            .iter()
            .filter(|info| info.collection.is_some())
            .map(|info| info.symbol)
            .collect();
        let mut declarations = Vec::new();
        for (symbol, template, fields) in self.pending_structs.take().unwrap_or_default() {
            field_types_by_symbol.insert(symbol, fields);
            declarations.push((symbol, Some(template), self.struct_templates[&template]));
        }
        for structure in &module.structs {
            if structure.type_params.is_empty()
                && let Some(symbol) = self.resolution.symbol_at(structure.name.span)
            {
                declarations.push((symbol, None, structure));
            }
        }
        let mut struct_infos = Vec::new();
        for (symbol, template, structure) in declarations {
            let (layout, copyable, layout_ok) = match type_layout_and_copy(
                Type::Struct(symbol),
                &field_types_by_symbol,
                &enum_payloads_by_symbol,
                &nominal_names,
                &self.resource_symbols,
                &collection_symbols,
                &mut Vec::new(),
                &mut layout_cache,
            ) {
                Ok(result) => (result.0, result.1, true),
                Err(LayoutCheckError::Cycle { name }) => {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "struct `{}` has a recursive by-value field cycle involving `{name}`",
                            structure.name.name
                        ),
                        structure.name.span,
                    );
                    (Layout { size: 0, align: 1 }, false, false)
                }
                Err(LayoutCheckError::Layout(message)) => {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "struct `{}` has an invalid layout: {message}",
                            structure.name.name
                        ),
                        structure.name.span,
                    );
                    (Layout { size: 0, align: 1 }, false, false)
                }
            };
            let field_types = field_types_by_symbol
                .get(&symbol)
                .cloned()
                .unwrap_or_default();
            let mut offset = 0usize;
            let mut align = 1usize;
            let mut fields = Vec::new();
            for (index, field) in structure.fields.iter().enumerate() {
                let ty = field_types.get(index).copied().unwrap_or(Type::Error);
                let field_layout = if layout_ok {
                    type_layout_and_copy(
                        ty,
                        &field_types_by_symbol,
                        &enum_payloads_by_symbol,
                        &nominal_names,
                        &self.resource_symbols,
                        &collection_symbols,
                        &mut Vec::new(),
                        &mut layout_cache,
                    )
                    .map(|(layout, _)| layout)
                    .unwrap_or(Layout { size: 0, align: 1 })
                } else {
                    Layout { size: 0, align: 1 }
                };
                let aligned = checked_align_up(offset, field_layout.align.max(1)).unwrap_or(offset);
                let next = aligned.checked_add(field_layout.size).unwrap_or(aligned);
                fields.push(StructFieldInfo {
                    name: field.name.name.clone(),
                    ty,
                    offset: aligned,
                    has_default: field.default.is_some(),
                    span: field.span,
                });
                offset = next;
                align = align.max(field_layout.align.max(1));
            }
            let size = if layout_ok {
                layout.size
            } else {
                checked_align_up(offset, align).unwrap_or(0)
            };
            struct_infos.push(StructInfo {
                template,
                symbol,
                name: nominal_names[&symbol].clone(),
                fields,
                methods: HashMap::new(),
                // Resource invariants use the same invariant machinery
                // as ordinary structs since P3.17 (ADR-024 section B):
                // checked at complete construction and ordinary method
                // boundaries, never at destruction (the hook is
                // excluded by its verified identity in MIR lowering).
                has_invariants: !structure.invariants.is_empty(),
                is_resource: structure.is_resource,
                close_symbol: None,
                copyable,
                collection: None,
                layout: Layout { size, align },
            });
        }
        self.info.structs.extend(struct_infos);

        // Enum metadata: physical layout (4-byte tag plus payload union),
        // discriminants and copyability from the unified layout pass, so a
        // struct/enum by-value cycle is reported for both nominal kinds
        // (struct `E2017` above, enum `E2022` here).
        let mut enum_infos = Vec::new();
        for enumeration in &module.enums {
            if !enumeration.type_params.is_empty() {
                continue;
            }
            let Some(symbol) = self.resolution.symbol_at(enumeration.name.span) else {
                continue;
            };
            let payloads = enum_payloads_by_symbol
                .get(&symbol)
                .cloned()
                .unwrap_or_default();
            let structural = enum_layout_from_payloads(&payloads)
                .ok()
                .map(|(layout, payload_offset, _)| (layout, payload_offset));
            let (layout, copyable, layout_ok) = match type_layout_and_copy(
                Type::Enum(symbol),
                &field_types_by_symbol,
                &enum_payloads_by_symbol,
                &nominal_names,
                &self.resource_symbols,
                &collection_symbols,
                &mut Vec::new(),
                &mut layout_cache,
            ) {
                Ok((layout, copyable)) => (layout, copyable, true),
                Err(LayoutCheckError::Cycle { name }) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "enum `{}` has a recursive by-value payload cycle involving `{name}`",
                            enumeration.name.name
                        ),
                        enumeration.name.span,
                    );
                    (
                        structural
                            .map(|(layout, _)| layout)
                            .unwrap_or(Layout { size: 4, align: 4 }),
                        false,
                        false,
                    )
                }
                Err(LayoutCheckError::Layout(message)) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "enum `{}` has an invalid layout: {message}",
                            enumeration.name.name
                        ),
                        enumeration.name.span,
                    );
                    (
                        structural
                            .map(|(layout, _)| layout)
                            .unwrap_or(Layout { size: 4, align: 4 }),
                        false,
                        false,
                    )
                }
            };
            let _ = layout_ok;
            let payload_offset = structural.map(|(_, offset)| offset).unwrap_or(4);
            let offsets = enum_layout_from_payloads(&payloads)
                .map(|(_, _, offsets)| offsets)
                .unwrap_or_default();
            let discriminants = enum_discriminants_by_symbol
                .get(&symbol)
                .cloned()
                .unwrap_or_default();
            let mut variants = Vec::with_capacity(enumeration.variants.len());
            for (index, variant) in enumeration.variants.iter().enumerate() {
                let payload_types = payloads.get(index).cloned().unwrap_or_default();
                let payload_offsets = offsets.get(index).cloned().unwrap_or_default();
                let mut payload = Vec::with_capacity(payload_types.len());
                for (field_index, ty) in payload_types.iter().enumerate() {
                    payload.push(EnumPayloadFieldInfo {
                        ty: *ty,
                        offset: payload_offsets
                            .get(field_index)
                            .copied()
                            .unwrap_or(payload_offset),
                        span: variant
                            .payload
                            .get(field_index)
                            .map(|ty| ty.span)
                            .unwrap_or(variant.span),
                    });
                }
                variants.push(EnumVariantInfo {
                    name: variant.name.name.clone(),
                    discriminant: discriminants
                        .get(index)
                        .copied()
                        .unwrap_or(index.min(u32::MAX as usize) as u32),
                    payload,
                    span: variant.span,
                });
            }
            enum_infos.push(EnumInfo {
                template: None,
                symbol,
                name: enumeration.name.name.clone(),
                variants,
                copyable,
                payload_offset,
                layout,
            });
        }
        // Preserve specializations interned while resolving struct
        // field and enum payload types above: assigning the declared
        // enums must not drop their metadata (later interns of the same
        // payload return the existing symbol without re-pushing it).
        // A nested specialization can depend on a forward declaration.
        // Use the graph result before any outer enum reads its Copy flag.
        for info in &mut self.info.enums {
            if let Some(&(_, copyable)) = layout_cache.get(&info.symbol) {
                info.copyable = copyable;
            }
        }
        // Declared enums precede any pre-materialized builtins. All later
        // interning only appends, so this is the sole index adjustment.
        for (_, index) in self.info.builtin_enums.values_mut() {
            *index += enum_infos.len();
        }
        enum_infos.append(&mut self.info.enums);
        self.info.enums = enum_infos;
        // Struct/enum copyability is complete now, so provisional
        // `Option[T]` copyable flags (computed while some payload layout
        // was still unresolved) become exact before bodies are checked.
        self.finalize_synthetic_enums();

        self.collect_impl_patterns(module);
        for function in module.functions.iter().chain(methods) {
            if self.in_rejected_impl(function) {
                continue;
            }
            if function.type_params.is_empty() {
                self.declare_function_signature(function);
            } else {
                self.declare_generic(function);
            }
        }
        for structure in &module.structs {
            let Some(struct_symbol) = self.resolution.symbol_at(structure.name.span) else {
                continue;
            };
            let mut seen_methods = HashSet::new();
            let mut close_seen = false;
            for method in &structure.methods {
                if !seen_methods.insert(method.name.name.clone()) {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "duplicate method `{}` on struct `{}`",
                            method.name.name, structure.name.name
                        ),
                        method.name.span,
                    );
                }
                // ADR-021: the first `close` on a resource is validated
                // as the destruction hook below; later duplicates are
                // already E2017 above and are not revalidated as hooks.
                let is_first_close =
                    structure.is_resource && method.name.name == "close" && !close_seen;
                if method.name.name == "close" {
                    close_seen = true;
                }
                self.declare_method_signature(struct_symbol, method, is_first_close);
                if is_first_close {
                    self.validate_resource_hook(struct_symbol, &structure.name.name, method);
                }
            }
            if structure.is_resource && !close_seen {
                self.error(
                    DiagnosticCode::INVALID_RESOURCE,
                    format!(
                        "resource `{}` must declare exactly one private destruction \
                         hook `fn close(mut self)`; without it the owner cannot \
                         release its fields — declare the hook or use an ordinary struct",
                        structure.name.name
                    ),
                    structure.name.span,
                );
            }
        }
        let (valid_impls, concrete_headers) = self.validate_trait_implementations(module);
        self.check_impl_overlaps(module, &concrete_headers);
        self.validate_impl_patterns();
        self.validate_trait_declarations(module);
        self.validate_type_parameter_bounds(module);
        self.validate_pending_collection_bounds();

        // Checked predicate helper eligibility (P3.19, ADR-024
        // section C) is computed from the resolved declarations here,
        // after every signature exists and before any contract,
        // invariant or selected default in a predicate is checked, so
        // declaration order never matters for a helper use.
        self.compute_predicate_helpers(module);
        for declaration in &module.traits {
            self.check_trait_contracts(declaration);
        }
        self.prepare_trait_contracts(module);

        self.validate_default_expansion(module);

        for function in module.functions.iter().chain(methods) {
            if !function.type_params.is_empty() && !self.in_rejected_impl(function) {
                self.check_generic_body(function);
            }
        }

        for structure in &module.structs {
            let Some(struct_symbol) = self.resolution.symbol_at(structure.name.span) else {
                continue;
            };
            let struct_ty = Type::Struct(struct_symbol);
            for field in &structure.fields {
                let Some(default) = &field.default else {
                    continue;
                };
                let field_ty = self
                    .info
                    .struct_by_symbol(struct_symbol)
                    .and_then(|info| {
                        info.fields
                            .iter()
                            .find(|entry| entry.name == field.name.name)
                            .map(|entry| entry.ty)
                    })
                    .unwrap_or(Type::Error);
                self.begin_context(Type::void(), None);
                let _ = self.infer_expr(default, Some(field_ty));
                self.check_borrow_overlaps_expr(default);
            }
            for invariant in &structure.invariants {
                // Resource invariants (P3.17, ADR-024 section B) enter
                // the same machinery as ordinary struct invariants:
                // existing predicate typing, protected mutation
                // (`E2018` via `has_invariants`), `old` scalar capture
                // and invariant diagnostics (`E2020`/`E2019`). Resource
                // construction inside a predicate (including selected
                // defaults) stays impure through `check_predicate`.
                self.begin_context(Type::void(), Some(struct_symbol));
                if let Some(self_symbol) = self.resolution.symbol_at(invariant.span) {
                    self.local_types.insert(self_symbol, struct_ty);
                    self.info.record_symbol(self_symbol, struct_ty);
                }
                self.check_predicate(&invariant.expr, "invariant");
            }
            for method in &structure.methods {
                self.check_function_body(method, Some(struct_symbol));
            }
        }
        for (index, implementation) in module.impls.iter().enumerate() {
            if !valid_impls[index] {
                continue;
            }
            for method in &implementation.methods {
                let Some(target) = method
                    .receiver
                    .and_then(|r| self.resolution.symbol_at(r.span))
                    .and_then(|id| self.info.symbol_type(id))
                else {
                    continue;
                };
                let owner = match target {
                    Type::Struct(id) => Some(id),
                    _ => None,
                };
                self.check_function_body(method, owner);
            }
        }
        for function in &module.functions {
            if function.type_params.is_empty() {
                self.check_function_body(function, None);
            }
        }

        for test in &module.tests {
            self.begin_context(Type::void(), None);
            self.check_block(&test.body);
            self.check_borrow_overlaps_block(&test.body);
        }
        self.validate_nominal_instance_bounds();
        self.validate_pending_collection_bounds();
        self.finalize_synthetic_enums();
        self.info.synthetic_symbols = self.next_synthetic - self.synthetic_base;
        // Never lower an unchecked template, including an unused one.
        for function in module.functions.iter().chain(methods) {
            if self.in_rejected_impl(function) {
                continue;
            }
            if let Some(first) = function.type_params.first()
                && self
                    .resolution
                    .symbol_at(function.name.span)
                    .and_then(|symbol| self.generics.get(&symbol))
                    .is_none_or(|sig| sig.checked_body.is_none())
                && !self.diagnostics.iter().any(|diagnostic| {
                    diagnostic.severity == Severity::Error
                        && diagnostic.span.is_some_and(|span| {
                            span.file() == function.span.file()
                                && span.start() >= function.span.start()
                                && span.end() <= function.span.end()
                        })
                })
            {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "generic execution supports private functions with local bindings, returns, concrete expressions, conditions or forwarding calls; use a concrete function here",
                    first.span,
                );
            }
        }
    }

    fn in_rejected_impl(&self, function: &Function) -> bool {
        self.rejected_impl_spans.iter().any(|span| {
            span.file() == function.span.file()
                && function.span.start() >= span.start()
                && function.span.end() <= span.end()
        })
    }

    fn begin_context(&mut self, return_type: Type, self_struct: Option<SymbolId>) {
        self.current_return = return_type;
        self.local_types.clear();
        self.current_param_modes.clear();
        self.symbolic_roots.clear();
        self.symbolic_projections.clear();
        self.template_method_receivers.clear();
        self.scoped_symbols.clear();
        self.loop_bindings.clear();
        self.active_loop_borrows.clear();
        self.loop_depth = 0;
        self.current_self_struct = self_struct;
        self.in_ensures = false;
    }

    fn check_function_body(&mut self, function: &Function, self_struct: Option<SymbolId>) {
        let symbol = self.resolution.symbol_at(function.name.span);
        let signature = symbol.and_then(|symbol| self.signatures.get(&symbol).cloned());
        let (return_type, has_signature) = match signature {
            Some(signature) => (signature.return_type, true),
            None => (Type::Error, false),
        };
        self.begin_context(return_type, self_struct);
        if let Some(receiver) = function.receiver
            && let Some(self_symbol) = self.resolution.symbol_at(receiver.span)
        {
            self.current_param_modes.insert(
                self_symbol,
                match receiver.mode {
                    yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
                    yom_ast::ReceiverMode::Value => ParamMode::Read,
                },
            );
            if let Some(struct_symbol) = self_struct {
                self.local_types
                    .insert(self_symbol, Type::Struct(struct_symbol));
            }
        }
        for param in &function.params {
            if let Some(param_symbol) = self.resolution.symbol_at(param.name.span) {
                self.current_param_modes.insert(param_symbol, param.mode);
            }
        }
        for clause in &function.contracts {
            self.check_contract_clause(clause);
        }
        self.check_block(&function.body);
        self.check_borrow_overlaps_block(&function.body);
        if has_signature
            && !return_type.is_error()
            && !return_type.is_void()
            && !block_always_returns(&function.body)
        {
            let return_display = self.display_type(return_type);
            self.error(
                DiagnosticCode::MISSING_RETURN,
                format!("not all paths return a value of type `{return_display}`"),
                function.name.span,
            );
        }
    }

    fn declare_function_signature(&mut self, function: &Function) {
        let Some(symbol) = self.resolution.symbol_at(function.name.span) else {
            return;
        };
        let mut params = Vec::with_capacity(function.params.len());
        let mut param_modes = Vec::with_capacity(function.params.len());
        let mut param_names = Vec::with_capacity(function.params.len());
        for param in &function.params {
            let ty = self.resolve_type(&param.ty, false);
            params.push(ty);
            param_modes.push(param.mode);
            param_names.push(param.name.name.clone());
            if let Some(param_symbol) = self.resolution.symbol_at(param.name.span) {
                self.info.record_symbol(param_symbol, ty);
            }
        }
        let return_type = match &function.return_type {
            Some(ty) => self.resolve_type(ty, true),
            None => Type::void(),
        };
        self.info.record_function_return(symbol, return_type);
        self.info.function_infos.push((
            symbol,
            FunctionInfo {
                params: params.clone(),
                param_modes: param_modes.clone(),
                param_names: param_names.clone(),
                return_type,
            },
        ));
        if function.name.name == "main"
            && (!params.is_empty() || !(return_type.is_void() || return_type == Type::int()))
        {
            self.error(
                DiagnosticCode::INVALID_CONTROL_FLOW,
                "entry point `main` must take no parameters and return `void` or `int`",
                function.name.span,
            );
        }
        self.signatures.insert(
            symbol,
            FunctionSig {
                params,
                param_modes,
                param_names,
                return_type,
            },
        );
    }

    /// Validates the first `close` method of a resource as its
    /// destruction hook (ADR-021): exactly one private
    /// `fn close(mut self)` returning `void`, with no extra parameters
    /// and no contract clauses. Each defect is `E2026` at the hook
    /// name. Only a fully valid hook is recorded as the resource's
    /// `close_symbol`.
    fn validate_resource_hook(
        &mut self,
        struct_symbol: SymbolId,
        resource_name: &str,
        method: &Function,
    ) {
        let mut valid = true;
        let mut reject = |this: &mut Self, problem: &str| {
            valid = false;
            this.error(
                DiagnosticCode::INVALID_RESOURCE,
                format!(
                    "invalid destruction hook for resource `{resource_name}`: {problem}; \
                     the hook must be a private `fn close(mut self)` returning `void` \
                     with no extra parameters or contract clauses"
                ),
                method.name.span,
            );
        };
        if method.is_pub {
            reject(self, "the hook must not be `pub`");
        }
        match method.receiver {
            Some(receiver) if receiver.mode == yom_ast::ReceiverMode::Mut => {}
            Some(_) => {
                reject(self, "the hook receiver must be `mut self`");
            }
            None => {
                reject(self, "the hook must declare a `mut self` receiver");
            }
        }
        if !method.params.is_empty() {
            reject(self, "the hook takes no parameters besides `mut self`");
        }
        if !method.contracts.is_empty() {
            reject(self, "the hook must not declare contract clauses");
        }
        if let Some(symbol) = self.resolution.symbol_at(method.name.span)
            && let Some(return_type) = self.info.function_return_type(symbol)
            && !return_type.is_void()
        {
            reject(self, "the hook must return `void`");
        }
        if valid
            && let Some(symbol) = self.resolution.symbol_at(method.name.span)
            && let Some(info) = self
                .info
                .structs
                .iter_mut()
                .find(|info| info.symbol == struct_symbol)
        {
            info.close_symbol = Some(symbol);
        }
    }

    fn declare_method_signature(
        &mut self,
        struct_symbol: SymbolId,
        method: &Function,
        resource_hook_candidate: bool,
    ) {
        let Some(method_symbol) = self.resolution.symbol_at(method.name.span) else {
            return;
        };
        let struct_ty = Type::Struct(struct_symbol);
        let Some(receiver) = method.receiver else {
            // A resource's first `close` without a receiver is reported
            // as E2026 by hook validation instead (ADR-021), not as the
            // ordinary missing-receiver E2017.
            if !resource_hook_candidate {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!(
                        "method `{}` must declare a `self` or `mut self` receiver",
                        method.name.name
                    ),
                    method.name.span,
                );
            }
            return;
        };
        if let Some(receiver_symbol) = self.resolution.symbol_at(receiver.span) {
            self.info.record_symbol(receiver_symbol, struct_ty);
        }
        let mut method_params = Vec::with_capacity(method.params.len());
        let mut method_modes = Vec::with_capacity(method.params.len());
        let mut all_params = vec![struct_ty];
        let mut all_modes = vec![match receiver.mode {
            yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
            yom_ast::ReceiverMode::Value => ParamMode::Read,
        }];
        let mut method_names = vec!["self".to_owned()];
        let mut method_param_names = Vec::with_capacity(method.params.len());
        for param in &method.params {
            let ty = self.resolve_type(&param.ty, false);
            method_params.push(ty);
            method_modes.push(param.mode);
            all_modes.push(param.mode);
            method_names.push(param.name.name.clone());
            method_param_names.push(param.name.name.clone());
            all_params.push(ty);
            if let Some(param_symbol) = self.resolution.symbol_at(param.name.span) {
                self.info.record_symbol(param_symbol, ty);
            }
        }
        let return_type = match &method.return_type {
            Some(ty) => self.resolve_type(ty, true),
            None => Type::void(),
        };
        self.info.record_function_return(method_symbol, return_type);
        self.info.method_infos.push((
            method_symbol,
            FunctionInfo {
                params: all_params.clone(),
                param_modes: all_modes.clone(),
                param_names: method_names.clone(),
                return_type,
            },
        ));
        self.signatures.insert(
            method_symbol,
            FunctionSig {
                params: all_params,
                param_modes: all_modes,
                param_names: method_names,
                return_type,
            },
        );
        if let Some(info) = self
            .info
            .structs
            .iter_mut()
            .find(|info| info.symbol == struct_symbol)
        {
            info.methods.insert(
                method.name.name.clone(),
                MethodInfo {
                    symbol: method_symbol,
                    receiver: Some(receiver.mode),
                    params: method_params,
                    param_modes: method_modes,
                    param_names: method_param_names,
                    return_type,
                },
            );
        }
    }

    fn array_type(
        &mut self,
        element: Type,
        length: usize,
        element_span: SourceSpan,
        span: SourceSpan,
    ) -> Type {
        if element.is_error() {
            return Type::Error;
        }
        if self.is_resource_ty(element) {
            self.error_resource_storage(element, element_span, "an array element");
            return Type::Error;
        }
        let array_element = match element {
            Type::Primitive(primitive) if primitive != Primitive::Void => {
                ArrayElement::Primitive(primitive)
            }
            Type::Struct(symbol) => ArrayElement::Struct(symbol),
            _ => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "array element type must be a primitive or struct type",
                    element_span,
                );
                return Type::Error;
            }
        };
        if !self.validate_array_layout(array_element, length, span) {
            return Type::Error;
        }
        Type::Array {
            element: array_element,
            length,
        }
    }

    fn resolve_type(&mut self, ty: &TypeExpr, allow_void: bool) -> Type {
        self.resolve_type_with(ty, allow_void, &TypeBindings::plain())
    }

    // Merged uses carry the registry's declaring symbol. A standalone
    // unqualified type may only resolve in its own defining source.
    fn nominal_use(&self, ident: &Ident) -> Option<Type> {
        if let Some(ty) = self.nominal_uses.get(&ident.span) {
            return Some(*ty);
        }
        let local = |symbol: &&SymbolId| {
            self.resolution
                .symbols()
                .get(**symbol)
                .and_then(|s| s.span)
                .is_some_and(|span| span.file() == ident.span.file())
        };
        self.struct_symbols
            .get(&ident.name)
            .filter(local)
            .copied()
            .map(Type::Struct)
            .or_else(|| {
                self.enum_symbols
                    .get(&ident.name)
                    .filter(local)
                    .copied()
                    .map(Type::Enum)
            })
    }

    fn resolve_type_with(
        &mut self,
        ty: &TypeExpr,
        allow_void: bool,
        bindings: &TypeBindings<'_>,
    ) -> Type {
        if let Some(array) = &ty.array {
            let element = self.resolve_type_with(&array.element, false, bindings);
            if bindings.validate_only {
                return self.validation_array_type(
                    element,
                    &array.element,
                    array.length,
                    ty.span,
                    bindings,
                );
            }
            return self.array_type(element, array.length, array.element.span, ty.span);
        }
        if ty.name.name == "Self"
            && let Some(self_type) = bindings.self_type
        {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Self` does not take type arguments",
                    ty.span,
                );
                return Type::Error;
            }
            return self_type;
        }
        if let Some(index) = bindings
            .params
            .iter()
            .position(|param| param.name == ty.name.name)
        {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
                return Type::Error;
            }
            return bindings.args.get(index).copied().unwrap_or(Type::Error);
        }
        let nominal = self.nominal_use(&ty.name);
        if let Some(Type::Struct(symbol)) = nominal
            && let Some(&decl) = self.struct_templates.get(&symbol)
        {
            if bindings.validate_only {
                if !self.validate_nominal_bindings(
                    &decl.name,
                    &decl.type_params,
                    false,
                    ty,
                    bindings,
                ) {
                    return Type::Error;
                }
                return Type::Struct(symbol);
            }
            return self.resolve_nominal_instance(
                symbol,
                &decl.name,
                &decl.type_params,
                ty,
                bindings,
            );
        }
        if let Some(Type::Enum(symbol)) = nominal
            && let Some(&(decl, _)) = self.enum_templates.get(&symbol)
        {
            if bindings.validate_only {
                if !self.validate_nominal_bindings(
                    &decl.name,
                    &decl.type_params,
                    true,
                    ty,
                    bindings,
                ) {
                    return Type::Error;
                }
                return Type::Enum(symbol);
            }
            return self.resolve_nominal_instance(
                symbol,
                &decl.name,
                &decl.type_params,
                ty,
                bindings,
            );
        }
        // Compiler-known collections (ADR-040): always available without an
        // import, reserved against user declarations, and never shadowed.
        if ty.qualifier.is_none()
            && let Some(kind) = CollectionKind::from_name(&ty.name.name)
        {
            let Some(args) = &ty.type_args else {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` requires {} type argument(s); write `{}[{}]`",
                        kind.name(),
                        kind.arity(),
                        kind.name(),
                        match kind {
                            CollectionKind::List | CollectionKind::Set => "T",
                            CollectionKind::Map => "K, V",
                        }
                    ),
                    ty.span,
                );
                return Type::Error;
            };
            if args.len() != kind.arity() {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` expects {} type argument(s), found {}",
                        kind.name(),
                        kind.arity(),
                        args.len()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            let mut resolved = Vec::with_capacity(args.len());
            let mut failed = false;
            for (index, arg) in args.iter().enumerate() {
                if arg.array.is_none() && arg.type_args.is_none() && arg.name.name == "void" {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("`{}` type arguments cannot be `void`", kind.name()),
                        arg.span,
                    );
                    failed = true;
                    continue;
                }
                let ty = self.resolve_type_with(arg, false, bindings);
                if ty.is_error() {
                    failed = true;
                }
                resolved.push((ty, arg.span, index));
            }
            if failed {
                return if bindings.validate_only {
                    Self::validation_collection_type()
                } else {
                    Type::Error
                };
            }
            let mut storage_failed = false;
            for (value, span, index) in &resolved {
                if self.is_resource_ty(*value) {
                    let context = match (kind, *index) {
                        (CollectionKind::Map, 0) => "a Map key",
                        (CollectionKind::Map, _) => "a Map value",
                        _ => "a collection element",
                    };
                    self.error_resource_storage(*value, *span, context);
                    storage_failed = true;
                }
            }
            if storage_failed {
                return Type::Error;
            }
            if bindings.validate_only {
                return Self::validation_collection_type();
            }
            let types = resolved.into_iter().map(|(ty, _, _)| ty).collect();
            return self.intern_collection(kind, types, ty.span);
        }
        // User declarations, including generic structs handled above,
        // shadow the compiler-known `Option[T]` fallback (ADR-016).
        if ty.name.name == "Option"
            && !self.struct_symbols.contains_key("Option")
            && !self.enum_symbols.contains_key("Option")
        {
            let Some(args) = &ty.type_args else {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Option` alone is not a concrete type; write `Option[T]` \
                     with one payload type, such as `Option[int]`",
                    ty.span,
                );
                return Type::Error;
            };
            if args.len() != 1 {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`Option` expects exactly one payload type argument, found {}",
                        args.len()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            let arg = &args[0];
            if arg.array.is_none() && arg.type_args.is_none() && arg.name.name == "void" {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Option[T]` payload cannot be `void`",
                    arg.span,
                );
                return Type::Error;
            }
            let payload = self.resolve_type_with(arg, false, bindings);
            if payload.is_error() {
                return if bindings.validate_only {
                    Self::validation_enum_type()
                } else {
                    Type::Error
                };
            }
            if self.is_resource_ty(payload) {
                self.error_resource_storage(payload, arg.span, "an `Option` payload");
                return Type::Error;
            }
            if bindings.validate_only {
                return Self::validation_enum_type();
            }
            return self.intern_option(payload, ty.span);
        }
        // Compiler-known `Result[T, E]` application (ADR-016, P3.09):
        // the ordered pair of two payload types, of which only the
        // success side may be `void` (a unit `Ok` variant). An existing
        // user struct/enum named `Result` shadows the fallback in type
        // position and never takes type arguments, exactly like
        // `Option` above; lowercase contract `result` is unaffected.
        if ty.name.name == "Result"
            && !self.struct_symbols.contains_key("Result")
            && !self.enum_symbols.contains_key("Result")
        {
            let Some(args) = &ty.type_args else {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Result` alone is not a concrete type; write `Result[T, E]` \
                     with a success and an error payload type, such as \
                     `Result[int, string]`",
                    ty.span,
                );
                return Type::Error;
            };
            if args.len() != 2 {
                for (index, arg) in args.iter().enumerate() {
                    // A leading `void` is the one legal `void` payload
                    // position (unit `Ok`); resolving it as an ordinary
                    // type would add a second cascaded `E2006`.
                    if index == 0 && is_bare_void_type(arg) {
                        continue;
                    }
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`Result` expects exactly two payload type arguments, found {}",
                        args.len()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            let ok_arg = &args[0];
            let err_arg = &args[1];
            let ok_ty = if is_bare_void_type(ok_arg) {
                Type::void()
            } else {
                self.resolve_type_with(ok_arg, false, bindings)
            };
            if is_bare_void_type(err_arg) {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Result[T, E]` error payload cannot be `void`; only the \
                     success payload may be `void`",
                    err_arg.span,
                );
                return Type::Error;
            }
            let err_ty = self.resolve_type_with(err_arg, false, bindings);
            if bindings.validate_only {
                let mut resource_payload = false;
                if self.is_resource_ty(ok_ty) {
                    self.error_resource_storage(ok_ty, ok_arg.span, "a `Result` success payload");
                    resource_payload = true;
                }
                if self.is_resource_ty(err_ty) {
                    self.error_resource_storage(err_ty, err_arg.span, "a `Result` error payload");
                    resource_payload = true;
                }
                return if resource_payload {
                    Type::Error
                } else {
                    Self::validation_enum_type()
                };
            }
            if ok_ty.is_error() || err_ty.is_error() {
                return Type::Error;
            }
            let mut resource_payload = false;
            if self.is_resource_ty(ok_ty) {
                self.error_resource_storage(ok_ty, ok_arg.span, "a `Result` success payload");
                resource_payload = true;
            }
            if self.is_resource_ty(err_ty) {
                self.error_resource_storage(err_ty, err_arg.span, "a `Result` error payload");
                resource_payload = true;
            }
            if resource_payload {
                return Type::Error;
            }
            return self.intern_result(ok_ty, err_ty, ty.span);
        }
        // Compiler-provided `InputError` (ADR-020, P3.23): available
        // in type position everywhere, even without imports, and
        // reserved against struct/enum declarations (`E2023` above)
        // before ordinary lookup, so no user type shadows it here.
        // It takes no type arguments.
        if let Some(kind) = CompilerNominal::lookup(&ty.name.name) {
            if let Some(args) = &ty.type_args {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`{0}` does not take type arguments, found {1}; \
                         write `{0}` as the type",
                        kind.name(),
                        args.len()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            return if bindings.validate_only {
                Self::validation_enum_type()
            } else {
                self.intern_compiler_nominal(kind, ty.span)
            };
        }
        // Compiler-provided OS enums (ADR-029): available in type
        // position everywhere, even without imports, and reserved
        // against struct/enum declarations (`E2023` above) before
        // ordinary lookup, so no user type shadows them here. Like
        // `InputError`, they take no type arguments.
        if let Some(os) = os_enum_from_name(&ty.name.name) {
            if let Some(args) = &ty.type_args {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`{}` does not take type arguments, found {}; \
                         write `{}` as the type",
                        os.name(),
                        args.len(),
                        os.name()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            return if bindings.validate_only {
                Self::validation_enum_type()
            } else {
                self.intern_os_enum(os, ty.span)
            };
        }
        // Compiler-provided `JsonError` (ADR-030): available in type
        // position everywhere, even without imports, and reserved
        // against struct/enum declarations (`E2023` above) before
        // ordinary lookup, so no user type shadows it here. Like
        // `InputError` and the OS enums, it takes no type arguments.
        if ty.name.name == "JsonError" {
            if let Some(args) = &ty.type_args {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`JsonError` does not take type arguments, found {}; \
                         write `JsonError` as the type",
                        args.len()
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            return if bindings.validate_only {
                Self::validation_enum_type()
            } else {
                self.intern_json_error(ty.span)
            };
        }
        // Sealed owned types (ADR-029/ADR-030/ADR-031):
        // `Arguments`, `ProcessOutput`, `JsonValue` and `Child`
        // are compiler-provided sealed handles,
        // available in type position everywhere, even without
        // imports, and reserved against struct/enum declarations
        // (`E2023` above) before ordinary lookup, so no user type
        // shadows them here. Like the OS enums, they take no type
        // arguments. None is a primitive or an array element
        // (the array branch above rejects them), and none has
        // any constructor or implicit conversion: values come only
        // from the compiler-provided operations, or (except for
        // the never-cloneable `Child`, ADR-031) an explicit
        // `clone` of such a value — never from integers, buffers,
        // member syntax or a call.
        if let Some(sealed_ty) = sealed_type_from_name(&ty.name.name) {
            if let Some(args) = &ty.type_args {
                for arg in args {
                    let _ = self.resolve_type_with(arg, false, bindings);
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "`{}` does not take type arguments, found {}; \
                         write `{}` as the type",
                        ty.name.name,
                        args.len(),
                        ty.name.name
                    ),
                    ty.span,
                );
                return Type::Error;
            }
            return sealed_ty;
        }
        if let Some(args) = &ty.type_args {
            for arg in args {
                let _ = self.resolve_type_with(arg, false, bindings);
            }
            if ty.name.name == "Option" {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Option` is declared as a user type here and does not take \
                     type arguments; use the declared type or rename it",
                    ty.span,
                );
            } else if ty.name.name == "Result" {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Result` is declared as a user type here and does not take \
                     type arguments; use the declared type or rename it",
                    ty.span,
                );
            } else {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!(
                        "type `{}` does not take type arguments; only the \
                         compiler-known `Option[T]` and `Result[T, E]` do",
                        ty.name.name
                    ),
                    ty.span,
                );
            }
            return Type::Error;
        }
        match Primitive::from_name(&ty.name.name) {
            Some(Primitive::Void) if !allow_void => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`void` is only valid as a function return type",
                    ty.span,
                );
                Type::Error
            }
            Some(primitive) => Type::Primitive(primitive),
            None => {
                if let Some(ty) = nominal {
                    return ty;
                }
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("unknown type `{}`", ty.name.name),
                    ty.span,
                );
                Type::Error
            }
        }
    }

    fn validation_enum_type() -> Type {
        Type::Enum(SymbolId::from_index(u32::MAX as usize))
    }

    fn validation_collection_type() -> Type {
        Type::Struct(SymbolId::from_index(u32::MAX as usize))
    }

    fn validation_array_type(
        &mut self,
        element: Type,
        element_expr: &TypeExpr,
        length: usize,
        span: SourceSpan,
        bindings: &TypeBindings<'_>,
    ) -> Type {
        if element.is_error() {
            return Type::Error;
        }
        if self.is_resource_ty(element) {
            self.error_resource_storage(element, element_expr.span, "an array element");
            return Type::Error;
        }
        let array_element = match element {
            Type::Primitive(primitive) if primitive != Primitive::Void => {
                ArrayElement::Primitive(primitive)
            }
            Type::Struct(symbol) => ArrayElement::Struct(symbol),
            _ => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "array element type must be a primitive or struct type",
                    element_expr.span,
                );
                return Type::Error;
            }
        };
        let element_layout = match array_element {
            ArrayElement::Primitive(primitive) => Some(primitive.layout()),
            ArrayElement::Struct(symbol) => match self.info.struct_by_symbol(symbol) {
                Some(info) => Some(info.layout),
                None => match self.validation_layout(element_expr, bindings) {
                    Some(Ok(layout)) => Some(layout),
                    Some(Err(message)) => {
                        self.error(DiagnosticCode::LITERAL_OUT_OF_RANGE, message, span);
                        return Type::Error;
                    }
                    None => None,
                },
            },
        };
        if !self.validate_array_layout_value(element_layout, length, span) {
            return Type::Error;
        }
        Type::Array {
            element: array_element,
            length,
        }
    }

    fn validation_type(&self, ty: &TypeExpr, bindings: &TypeBindings<'_>) -> Option<Type> {
        if let Some(array) = &ty.array {
            return Some(Type::Array {
                element: ArrayElement::Primitive(Primitive::Bool),
                length: array.length,
            });
        }
        if ty.name.name == "Self" {
            return bindings.self_type.filter(|ty| !ty.is_error());
        }
        if let Some(index) = bindings
            .params
            .iter()
            .position(|param| param.name == ty.name.name)
        {
            return bindings
                .args
                .get(index)
                .copied()
                .filter(|ty| !ty.is_error());
        }
        if let Some(primitive) = Primitive::from_name(&ty.name.name) {
            return Some(Type::Primitive(primitive));
        }
        if let Some(symbol) = self.struct_symbols.get(&ty.name.name).copied() {
            return Some(Type::Struct(symbol));
        }
        if let Some(symbol) = self.enum_symbols.get(&ty.name.name).copied() {
            return Some(Type::Enum(symbol));
        }
        if ty.name.name == "Option"
            || ty.name.name == "Result"
            || CompilerNominal::lookup(&ty.name.name).is_some()
            || ty.name.name == "JsonError"
            || os_enum_from_name(&ty.name.name).is_some()
        {
            return Some(Self::validation_enum_type());
        }
        sealed_type_from_name(&ty.name.name)
    }

    fn validation_layout(
        &self,
        ty: &TypeExpr,
        bindings: &TypeBindings<'_>,
    ) -> Option<Result<Layout, String>> {
        if let Some(array) = &ty.array {
            let element = match self.validation_layout(&array.element, bindings)? {
                Ok(layout) => layout,
                Err(message) => return Some(Err(message)),
            };
            return Some(
                array_layout(element, array.length)
                    .map_err(|_| "array layout overflows the target size".to_owned()),
            );
        }
        if ty.name.name == "Self" {
            let ty = bindings.self_type.filter(|ty| !ty.is_error())?;
            return self.info.layout_of(ty).map(Ok);
        }
        if let Some(index) = bindings
            .params
            .iter()
            .position(|param| param.name == ty.name.name)
        {
            let ty = bindings
                .args
                .get(index)
                .copied()
                .filter(|ty| !ty.is_error())?;
            return self.info.layout_of(ty).map(Ok);
        }
        if let Some(primitive) = Primitive::from_name(&ty.name.name) {
            return Some(Ok(primitive.layout()));
        }
        if let Some(symbol) = self.struct_symbols.get(&ty.name.name).copied() {
            if let Some(decl) = self.struct_templates.get(&symbol).copied() {
                let args = ty.type_args.as_deref().unwrap_or_default();
                if args.len() != decl.type_params.len() {
                    return None;
                }
                let mut layouts = Vec::with_capacity(decl.fields.len());
                for field in &decl.fields {
                    let layout = if let Some(index) = decl
                        .type_params
                        .iter()
                        .position(|param| param.name == field.ty.name.name)
                    {
                        match self.validation_layout(&args[index], bindings)? {
                            Ok(layout) => layout,
                            Err(message) => return Some(Err(message)),
                        }
                    } else if field.ty.array.is_none() && field.ty.type_args.is_none() {
                        Primitive::from_name(&field.ty.name.name)?.layout()
                    } else {
                        return None;
                    };
                    layouts.push(layout);
                }
                return Some(
                    crate::layout::struct_layout(&layouts)
                        .map(|(layout, _)| layout)
                        .map_err(|_| "struct size overflows the target".to_owned()),
                );
            }
            return self
                .info
                .struct_by_symbol(symbol)
                .map(|info| Ok(info.layout));
        }
        if let Some(symbol) = self.enum_symbols.get(&ty.name.name).copied() {
            if let Some((decl, _)) = self.enum_templates.get(&symbol).cloned() {
                let args = ty.type_args.as_deref().unwrap_or_default();
                if args.len() != decl.type_params.len() {
                    return None;
                }
                let mut payloads = Vec::with_capacity(decl.variants.len());
                for variant in &decl.variants {
                    let mut payload = Vec::with_capacity(variant.payload.len());
                    for payload_ty in &variant.payload {
                        let resolved = if let Some(index) = decl
                            .type_params
                            .iter()
                            .position(|param| param.name == payload_ty.name.name)
                        {
                            self.validation_type(&args[index], bindings)?
                        } else {
                            self.validation_type(payload_ty, bindings)?
                        };
                        payload.push(resolved);
                    }
                    payloads.push(payload);
                }
                return Some(match enum_layout_from_payloads(&payloads) {
                    Ok((layout, _, _)) => Ok(layout),
                    Err(LayoutCheckError::Layout(message)) => Err(message),
                    Err(LayoutCheckError::Cycle { name }) => {
                        Err(format!("enum layout cycle involving `{name}`"))
                    }
                });
            }
            return self.info.enum_by_symbol(symbol).map(|info| Ok(info.layout));
        }
        if ty.name.name == "Option"
            && !self.struct_symbols.contains_key("Option")
            && !self.enum_symbols.contains_key("Option")
        {
            let args = ty.type_args.as_deref().unwrap_or_default();
            let [payload] = args else {
                return None;
            };
            let payload = self.validation_type(payload, bindings)?;
            if payload == Type::Primitive(Primitive::Void) {
                return None;
            }
            return Some(match enum_layout_from_payloads(&[vec![], vec![payload]]) {
                Ok((layout, _, _)) => Ok(layout),
                Err(LayoutCheckError::Layout(message)) => Err(message),
                Err(LayoutCheckError::Cycle { name }) => {
                    Err(format!("enum layout cycle involving `{name}`"))
                }
            });
        }
        if ty.name.name == "Result"
            && !self.struct_symbols.contains_key("Result")
            && !self.enum_symbols.contains_key("Result")
        {
            let args = ty.type_args.as_deref().unwrap_or_default();
            let [ok, err] = args else {
                return None;
            };
            let ok = self.validation_type(ok, bindings)?;
            let err = self.validation_type(err, bindings)?;
            let ok_payload = if ok == Type::Primitive(Primitive::Void) {
                Vec::new()
            } else {
                vec![ok]
            };
            return Some(match enum_layout_from_payloads(&[ok_payload, vec![err]]) {
                Ok((layout, _, _)) => Ok(layout),
                Err(LayoutCheckError::Layout(message)) => Err(message),
                Err(LayoutCheckError::Cycle { name }) => {
                    Err(format!("enum layout cycle involving `{name}`"))
                }
            });
        }
        if let Some(layout) = compiler_enum_layout(&ty.name.name) {
            return Some(layout);
        }
        sealed_type_from_name(&ty.name.name).map(|_| Ok(Layout { size: 8, align: 8 }))
    }

    fn validate_nominal_bindings(
        &mut self,
        name: &Ident,
        type_params: &[Ident],
        is_enum: bool,
        ty: &TypeExpr,
        bindings: &TypeBindings<'_>,
    ) -> bool {
        let arity = type_params.len();
        let args = ty.type_args.as_deref().unwrap_or_default();
        if args.len() != arity {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                format!(
                    "`{}` expects {} type arguments, found {}",
                    name.name,
                    arity,
                    args.len()
                ),
                ty.span,
            );
            return false;
        }
        let mut valid = true;
        for arg in args {
            let resolved = self.resolve_type_with(arg, false, bindings);
            if self.is_resource_ty(resolved) {
                self.error_resource_storage(resolved, arg.span, "a generic type argument");
                valid = false;
            }
        }
        if let Some(layout) = self.validation_layout(ty, bindings) {
            match layout {
                Ok(layout) if layout.size > MAX_AGGREGATE_BYTES => {
                    if is_enum {
                        self.error(
                            DiagnosticCode::ENUM_ERROR,
                            format!(
                                "enum size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                                layout.size
                            ),
                            ty.span,
                        );
                    } else {
                        self.error(
                            DiagnosticCode::STRUCT_ERROR,
                            "generic struct exceeds the maximum layout size",
                            ty.span,
                        );
                    }
                    valid = false;
                }
                Ok(_) => {}
                Err(message) => {
                    let code = if is_enum {
                        DiagnosticCode::ENUM_ERROR
                    } else {
                        DiagnosticCode::STRUCT_ERROR
                    };
                    self.error(code, message, ty.span);
                    valid = false;
                }
            }
        }
        valid
    }

    fn validate_array_layout(
        &mut self,
        element: ArrayElement,
        length: usize,
        span: SourceSpan,
    ) -> bool {
        let element_layout = match element {
            ArrayElement::Primitive(primitive) => Some(primitive.layout()),
            ArrayElement::Struct(symbol) => {
                self.info.struct_by_symbol(symbol).map(|info| info.layout)
            }
        };
        self.validate_array_layout_value(element_layout, length, span)
    }

    fn validate_array_layout_value(
        &mut self,
        element_layout: Option<Layout>,
        length: usize,
        span: SourceSpan,
    ) -> bool {
        if length > MAX_ARRAY_LENGTH {
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                format!(
                    "array length {length} exceeds the Phase 2 limit of {MAX_ARRAY_LENGTH} elements"
                ),
                span,
            );
            return false;
        }
        let Some(element_layout) = element_layout else {
            // Struct layouts are not available yet while resolving struct field
            // types; the struct layout pass validates the aggregate size.
            return true;
        };
        match array_layout(element_layout, length) {
            Ok(layout) if layout.size <= MAX_AGGREGATE_BYTES => true,
            Ok(layout) => {
                self.error(
                    DiagnosticCode::LITERAL_OUT_OF_RANGE,
                    format!(
                        "array size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                        layout.size
                    ),
                    span,
                );
                false
            }
            Err(_) => {
                self.error(
                    DiagnosticCode::LITERAL_OUT_OF_RANGE,
                    "array layout overflows the target size",
                    span,
                );
                false
            }
        }
    }

    fn display_type(&self, ty: Type) -> String {
        match ty {
            Type::Primitive(primitive) => primitive.name().to_owned(),
            Type::Struct(symbol) => self
                .info
                .struct_by_symbol(symbol)
                .map(|info| info.name.clone())
                .unwrap_or_else(|| ty.name()),
            Type::Enum(symbol) => self
                .info
                .enum_by_symbol(symbol)
                .map(|info| info.name.clone())
                .unwrap_or_else(|| ty.name()),
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => ty.name(),
            Type::Array { element, length } => {
                format!("[{}; {length}]", self.display_type(element.to_type()))
            }
            Type::Error => "<error>".to_owned(),
        }
    }

    fn check_contract_clause(&mut self, clause: &ContractClause) {
        // Outcome selectors (P3.32, ADR-025) are validated before the
        // predicate: an invalid selector emits one `E2027` and suppresses
        // the predicate's secondary checks for that clause only, while
        // every other clause is still checked independently. A valid
        // selector (or no selector) checks the predicate normally, so a
        // non-matching clause can never hide a static error.
        if let Some(selector) = &clause.selector
            && self.reject_invalid_result_selector(clause.kind, selector)
        {
            return;
        }
        let previous = self.in_ensures;
        self.in_ensures = clause.kind == ContractKind::Ensures;
        self.check_predicate(&clause.expr, "contract");
        self.in_ensures = previous;
    }

    /// Validates an `ensures` outcome selector (P3.32, ADR-025) against
    /// the enclosing function's checked return type (`current_return`,
    /// set by `check_function_body` before its clauses). Returns `true`
    /// when the clause was rejected and its predicate must be suppressed.
    ///
    /// Precedence (ADR-025): an unknown tag is rejected first, with one
    /// `E2027` spanning `Result` through the tag; only a known tag then
    /// requires the return type to be a compiler-interned `Result[T, E]`
    /// specialization — a user enum named `Result` never qualifies. When
    /// the return type already failed resolution (`Type::Error`) the
    /// dependent return-type rejection is suppressed instead, and the
    /// predicate is checked normally (its own `result` uses already see
    /// the error type). A selector on a non-`ensures` clause cannot be
    /// produced by the parser (it reports `E1101` there); reject it here
    /// too so hand-built ASTs fail closed instead of silently ignoring
    /// the guard in lowering.
    fn reject_invalid_result_selector(
        &mut self,
        kind: ContractKind,
        selector: &ResultSelector,
    ) -> bool {
        if kind != ContractKind::Ensures {
            self.error(
                DiagnosticCode::SYNTAX_ERROR,
                "`Result.<tag>:` outcome selectors are only allowed in `ensures` clauses",
                selector.span,
            );
            return true;
        }
        if selector.tag.name != "Ok" && selector.tag.name != "Err" {
            self.error(
                DiagnosticCode::INVALID_RESULT_SELECTOR,
                format!(
                    "unknown `Result` outcome selector `Result.{}`; the allowed \
                     tags are `Result.Ok` and `Result.Err`",
                    selector.tag.name
                ),
                selector.span,
            );
            return true;
        }
        let return_ty = self.current_return;
        if return_ty.is_error() {
            return false;
        }
        if self.result_spec_pair(return_ty).is_some() {
            return false;
        }
        let display = self.display_type(return_ty);
        let lookalike = match return_ty {
            Type::Enum(symbol) => self
                .info
                .enum_by_symbol(symbol)
                .is_some_and(|info| info.name == "Result"),
            _ => false,
        };
        self.error(
            DiagnosticCode::INVALID_RESULT_SELECTOR,
            format!(
                "`Result.{tag}:` selectors require the function to return a \
                 compiler-known `Result[T, E]`, found `{display}`{lookalike}; \
                 use an unconditional `ensures` clause instead",
                tag = selector.tag.name,
                lookalike = if lookalike {
                    " (a user enum named `Result` is not the compiler-known `Result[T, E]`)"
                } else {
                    ""
                },
            ),
            selector.span,
        );
        true
    }

    /// Computes checked predicate helper eligibility (P3.19,
    /// ADR-024 section C) by resolved identity from the module's free
    /// function declarations. A helper qualifies only when it is a
    /// same-module ordinary free function over read-only `int`/`bool`
    /// parameters returning `bool`, carries no contracts, and its
    /// entire body is one `return` of a whitelist expression over its
    /// own parameters (see `predicate_helper_expr_ok`). Any extra
    /// statement — before or after the return, even if unreachable —
    /// disqualifies it, as do nested calls, loops, recursion,
    /// mutation, allocation, projections, arithmetic or hidden
    /// effects of any kind, so the subset terminates syntactically
    /// without relying on tests or optimizer facts. Methods, imports
    /// and builtins are never eligible (they are not in
    /// `module.functions` or fail the shape checks).
    ///
    /// The return expression is also type-checked under the normal
    /// rules with diagnostics suppressed (the ordinary body check
    /// re-reports any defect exactly once, later), so an ill-typed
    /// body cannot qualify while no diagnostic is duplicated:
    /// declaration order is irrelevant because every signature is
    /// already declared when this runs.
    fn compute_predicate_helpers(&mut self, module: &'m Module) {
        for function in &module.functions {
            if function.receiver.is_some() || !function.contracts.is_empty() {
                continue;
            }
            let Some(symbol) = self.resolution.symbol_at(function.name.span) else {
                continue;
            };
            let Some(signature) = self.signatures.get(&symbol).cloned() else {
                continue;
            };
            if signature.return_type != Type::bool()
                || signature
                    .params
                    .iter()
                    .any(|ty| *ty != Type::int() && *ty != Type::bool())
                || signature
                    .param_modes
                    .iter()
                    .any(|mode| *mode != ParamMode::Read)
            {
                continue;
            }
            let [statement] = function.body.statements.as_slice() else {
                continue;
            };
            let StmtKind::Return { value: Some(expr) } = &statement.kind else {
                continue;
            };
            let param_symbols: HashSet<SymbolId> = function
                .params
                .iter()
                .filter_map(|param| self.resolution.symbol_at(param.name.span))
                .collect();
            if param_symbols.len() != function.params.len()
                || !self.predicate_helper_expr_ok(expr, &param_symbols)
            {
                continue;
            }
            self.begin_context(Type::bool(), None);
            for (param, ty) in function.params.iter().zip(signature.params.iter()) {
                if let Some(param_symbol) = self.resolution.symbol_at(param.name.span) {
                    self.local_types.insert(param_symbol, *ty);
                }
            }
            let diagnostic_count = self.diagnostics.len();
            let actual = self.infer_expr(expr, Some(Type::bool()));
            let well_typed = self.diagnostics.len() == diagnostic_count && actual == Type::bool();
            self.diagnostics.truncate(diagnostic_count);
            if well_typed {
                self.predicate_helpers.insert(symbol);
            }
        }
    }

    /// The syntactic whitelist for a checked helper's entire return
    /// expression (P3.19): only reads of the helper's own parameters,
    /// `int`/`bool` literals, scalar comparisons, `not`, `and` and
    /// `or`. Every other form — nested calls, member/index
    /// projections, arithmetic (including unary minus), float/string
    /// literals, allocations, `old(...)`, argument wrappers and `?` —
    /// disqualifies, including in operands that are unreachable at
    /// run time.
    fn predicate_helper_expr_ok(&self, expr: &Expr, param_symbols: &HashSet<SymbolId>) -> bool {
        match &expr.kind {
            ExprKind::IntLit(_) | ExprKind::BoolLit(_) => true,
            ExprKind::Name(ident) => self
                .resolution
                .symbol_at(ident.span)
                .is_some_and(|symbol| param_symbols.contains(&symbol)),
            ExprKind::Unary {
                op: UnaryOp::Not,
                operand,
            } => self.predicate_helper_expr_ok(operand, param_symbols),
            ExprKind::Binary {
                op:
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or,
                left,
                right,
            } => {
                self.predicate_helper_expr_ok(left, param_symbols)
                    && self.predicate_helper_expr_ok(right, param_symbols)
            }
            _ => false,
        }
    }

    /// Whether `callee` resolves by identity to an eligible checked
    /// predicate helper (P3.19): a plain name whose symbol is a
    /// same-module function in `predicate_helpers`. Qualified,
    /// method, imported, builtin and shadowed-local callees fail.
    fn is_checked_predicate_helper_call(&self, callee: &Expr) -> bool {
        let ExprKind::Name(ident) = &callee.kind else {
            return false;
        };
        let Some(symbol) = self.resolution.symbol_at(ident.span) else {
            return false;
        };
        self.resolution.symbols().get(symbol).is_some_and(|entry| {
            entry.kind == SymbolKind::Function
                && self.predicate_helpers.contains(&symbol)
                && entry
                    .span
                    .is_some_and(|declaration| declaration.file() == callee.span.file())
        })
    }

    /// Whether `callee` resolves by identity — never by spelling — to
    /// one of the two read-only length observation builtins admitted
    /// in contract and invariant predicates (ADR-045, F05-04A):
    /// `buffer_len` over a `buffer`, or `string_len` over a `string`.
    /// A user function, method, local or imported declaration with
    /// the same spelling resolves to a different symbol kind and is
    /// never admitted here; the argument's own type, mode and
    /// liveness are still checked by the ordinary call rules.
    fn length_observation_primitive(&self, callee: &Expr) -> Option<Primitive> {
        let ExprKind::Name(ident) = &callee.kind else {
            return None;
        };
        let entry = self
            .resolution
            .symbol_at(ident.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))?;
        if entry.kind != SymbolKind::Builtin {
            return None;
        }
        match entry.name.as_str() {
            "buffer_len" => Some(Primitive::Buffer),
            "string_len" => Some(Primitive::String),
            _ => None,
        }
    }

    /// Whether `callee` resolves by identity to a compiler builtin.
    /// Builtin calls keep their existing purity wording exactly
    /// (P3.19, ADR-024 section C).
    fn is_builtin_callee(&self, callee: &Expr) -> bool {
        let ExprKind::Name(ident) = &callee.kind else {
            return false;
        };
        self.resolution
            .symbol_at(ident.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))
            .is_some_and(|entry| entry.kind == SymbolKind::Builtin)
    }

    fn check_predicate(&mut self, expr: &Expr, label: &str) {
        let is_invariant = label != "contract";
        let purity_code = if is_invariant {
            DiagnosticCode::INVALID_INVARIANT
        } else {
            DiagnosticCode::CONTRACT_NOT_PURE
        };
        let bool_code = if is_invariant {
            DiagnosticCode::INVALID_INVARIANT
        } else {
            DiagnosticCode::CONTRACT_NOT_BOOL
        };
        let mut call_spans = Vec::new();
        let mut resource_spans = Vec::new();
        // Fail closed: when default-expansion validation has already
        // rejected the module with `E2017`, do not re-enter the recursive
        // purity traversal through selected defaults. The predicate's own
        // expression is still inferred below for its `bool` check.
        if !self.default_expansion_rejected {
            self.collect_contract_calls(
                expr,
                &mut call_spans,
                &mut resource_spans,
                &mut HashSet::new(),
            );
        }
        if !call_spans.is_empty() || !resource_spans.is_empty() {
            for (span, is_builtin, conversion) in call_spans {
                if let Some(call) = conversion
                    && self.infer_expr(call, None).is_error()
                {
                    continue;
                }
                // Builtin calls keep their existing wording exactly;
                // every other rejected call keeps the same phrase and
                // names the one exception — checked predicate helpers
                // (P3.19, ADR-024 section C).
                let message = if is_builtin {
                    format!("{label} expressions must be pure; calls are not allowed in {label}s")
                } else {
                    format!(
                        "{label} expressions must be pure; calls are not allowed in {label}s; \
                         only checked predicate helpers may be called in {label}s"
                    )
                };
                self.error(purity_code, message, span);
            }
            // Same code and span, but the reason is cleanup, not a
            // call: constructing a resource would run its destruction
            // hook when the temporary drops (ADR-021).
            for span in resource_spans {
                self.error(
                    purity_code,
                    format!(
                        "{label} expressions must be pure; constructing a resource in a \
                         {label} would run its destruction hook during cleanup, an \
                         implicit effect, so it is not allowed in {label}s"
                    ),
                    span,
                );
            }
            return;
        }
        let actual = self.infer_expr(expr, None);
        if !actual.is_error() && actual != Type::bool() {
            let actual_display = self.display_type(actual);
            self.error(
                bool_code,
                format!("{label} expression must have type `bool`, found `{actual_display}`"),
                expr.span,
            );
        }
    }

    /// Returns the declared defaults selected by a struct literal: fields
    /// omitted from `fields` that declare a default, in declaration order,
    /// as `(struct symbol, field index, default expression)`. An explicitly
    /// supplied field selects its given value instead, so its default is
    /// never part of the result. This one selection rule is shared by
    /// contract-purity inspection (P2.21) and default-cycle checking
    /// (P2.24); unknown structs select nothing here and are reported by
    /// ordinary struct-literal checking.
    fn selected_defaults(
        &self,
        type_name: &Ident,
        fields: &[FieldInit],
    ) -> Vec<(SymbolId, usize, &'m Expr)> {
        let Some(symbol) = self.struct_symbols.get(&type_name.name).copied() else {
            return Vec::new();
        };
        let Some(info) = self.info.struct_by_symbol(symbol) else {
            return Vec::new();
        };
        let Some(defaults) = self.field_defaults.get(&symbol) else {
            return Vec::new();
        };
        let mut selected = Vec::new();
        for (index, field_info) in info.fields.iter().enumerate() {
            if fields
                .iter()
                .any(|field| field.name.name == field_info.name)
            {
                continue;
            }
            if let Some(Some(default)) = defaults.get(index).copied() {
                selected.push((symbol, index, default));
            }
        }
        selected
    }

    /// Collects call spans that evaluating `expr` as a predicate would
    /// perform, including calls hidden in field defaults selected by a
    /// struct literal in the predicate (P2.21, effective purity). A field
    /// supplied explicitly in the literal selects its given value instead,
    /// so its default is not inspected; a read of an already-constructed
    /// value (a name or member chain) selects no default. `old(...)`
    /// subtrees are skipped so invalid captures keep reporting `E2019`
    /// from capture checking rather than being converted to, or masked
    /// as, a purity error. Calls to checked predicate helpers
    /// (P3.19) and calls to the resolved length observation builtins
    /// (ADR-045) are not collected, but their arguments are still
    /// recursively inspected, so a hidden impure argument or selected
    /// default fails at its own underlying site; every other call is
    /// collected with whether its callee is a builtin, so the caller
    /// can keep the existing builtin wording exactly. Default
    /// expansion is visited by field identity
    /// (`visited` holds the `(struct symbol, field index)` of each default
    /// already expanded for this predicate): distinct fields — including
    /// distinct fields of the same struct reached through a default —
    /// each expand once, while revisiting the same field default stops
    /// that branch. This bounds traversal without unbounded recursion
    /// and diagnoses each distinct call site once per predicate (general
    /// default-cycle diagnostics belong to P2.24).
    fn collect_contract_calls<'e>(
        &self,
        expr: &'e Expr,
        spans: &mut Vec<(SourceSpan, bool, Option<&'e Expr>)>,
        resource_spans: &mut Vec<SourceSpan>,
        visited: &mut HashSet<(SymbolId, usize)>,
    ) where
        'm: 'e,
    {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => {}
            ExprKind::Unary { operand, .. } => {
                self.collect_contract_calls(operand, spans, resource_spans, visited)
            }
            ExprKind::Binary { left, right, .. } => {
                self.collect_contract_calls(left, spans, resource_spans, visited);
                self.collect_contract_calls(right, spans, resource_spans, visited);
            }
            ExprKind::Call { callee, args, .. } => {
                // Checked predicate helpers (P3.19) and the resolved
                // read-only length observations (ADR-045) are admitted
                // by resolved identity; their arguments are still
                // recursively checked below, so an impure nested call
                // or a selected impure default inside an argument is
                // still collected at its own site. Every other call —
                // an ineligible user function (including an impostor
                // spelled like a length builtin), a method, an import
                // (including a qualified call), any other builtin
                // (allocation, mutation, `len`, `to_string`,
                // conversions), an enum construction or any other
                // callee shape — is collected at the whole call span.
                // Helper eligibility itself is unchanged: a helper
                // whose body calls a length builtin is not admitted
                // by this arm.
                if !self.is_checked_predicate_helper_call(callee)
                    && self.length_observation_primitive(callee).is_none()
                {
                    let conversion = self.conversion_family(callee).map(|_| expr);
                    spans.push((expr.span, self.is_builtin_callee(callee), conversion));
                }
                self.collect_contract_calls(callee, spans, resource_spans, visited);
                for arg in args {
                    self.collect_contract_calls(arg, spans, resource_spans, visited);
                }
            }
            ExprKind::Member { object, .. } => {
                self.collect_contract_calls(object, spans, resource_spans, visited)
            }
            ExprKind::Index { object, index } => {
                self.collect_contract_calls(object, spans, resource_spans, visited);
                self.collect_contract_calls(index, spans, resource_spans, visited);
            }
            ExprKind::StructLit {
                type_name, fields, ..
            } => {
                // ADR-021: constructing a resource in a predicate would
                // run its destruction hook on cleanup, an effect, so it
                // is impure exactly like a call (E2013/E2020 via the
                // caller's purity code). This also covers resource
                // literals reached through selected field defaults,
                // which recurse through this same traversal.
                if let Some(symbol) = self.struct_symbols.get(&type_name.name)
                    && self.resource_symbols.contains(symbol)
                {
                    resource_spans.push(expr.span);
                }
                for field in fields {
                    self.collect_contract_calls(&field.value, spans, resource_spans, visited);
                }
                // Only omitted fields evaluate their defaults; explicit
                // fields select their given value in lowering (see
                // `selected_defaults`).
                for (symbol, index, default) in self.selected_defaults(type_name, fields) {
                    if !visited.insert((symbol, index)) {
                        continue;
                    }
                    self.collect_contract_calls(default, spans, resource_spans, visited);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.collect_contract_calls(element, spans, resource_spans, visited);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                self.collect_contract_calls(value, spans, resource_spans, visited)
            }
            ExprKind::Old(_) => {
                // Calls and defaults inside `old(...)` are validated by the
                // old-capture checker and reported as `E2019` rather than
                // generic purity `E2013`/`E2020`.
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.collect_contract_calls(inner, spans, resource_spans, visited);
            }
            ExprKind::Propagate(inner) => {
                // Propagation is an effect with a possible early return
                // (P3.10, ADR-018), never a pure predicate step: report
                // it at the whole `operand?` span (`E2013`/`E2020` via
                // the caller's purity code) and still inspect the
                // operand for calls/defaults it would evaluate.
                spans.push((expr.span, false, None));
                self.collect_contract_calls(inner, spans, resource_spans, visited);
            }
        }
    }

    /// Validates field-default expansion before any recursive consumer
    /// (predicate purity here, HIR lowering in the driver), reporting the
    /// first failure as `E2017` (P2.24/ADR-007).
    ///
    /// Every declared field default is a node, identified by field rather
    /// than by struct, so re-entering the same struct through a different
    /// field is acyclic when that field's default terminates. An edge from
    /// a default to each default it *selects* while being evaluated: a
    /// struct literal omitting that field, wherever the literal appears in
    /// the default expression — inside an explicit field value, a call
    /// argument, an array element, or any other evaluated subexpression.
    /// Explicitly supplied fields select their value and create no edge,
    /// so `S { x: 1 }.x` terminates a would-be self-selection. Ordinary
    /// calls create no edge into the callee body: call recursion is a
    /// runtime property, not default expansion, while literals in the
    /// call's arguments (and receiver) are still followed. `old(...)`
    /// subtrees are skipped for the same reason as in purity checking:
    /// they are validated as captures (`E2019`), not evaluated defaults.
    ///
    /// A cycle exists exactly when expansion reaches a field already on
    /// the active selection path; selecting the same acyclic default
    /// repeatedly (a shared/diamond expansion) finishes that field first
    /// and is not a cycle. For acyclic input the ADR-007 budgets also
    /// bound one expanded path (128 expression nodes, surrounding
    /// expression included) and the module's total introduced nodes
    /// (100,000, counted per occurrence), computed iteratively from
    /// memoized costs without building expanded trees. Reporting here,
    /// during type checking, and failing closed (see
    /// `default_expansion_rejected`), keeps cyclic or over-budget
    /// programs from reaching recursive purity inspection or HIR
    /// lowering, which substitute defaults into struct literals; the
    /// driver stops on type diagnostics before lowering in any case.
    fn validate_default_expansion(&mut self, module: &'m Module) {
        let (nodes, defaults, tables) = self.default_graph_inputs(module);
        if let Some((cycle, span)) = self.find_default_cycle(&nodes, &defaults, &tables) {
            self.default_expansion_rejected = true;
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                format!(
                    "cyclic field default expansion: {cycle}; a default cannot select \
                     itself, directly or indirectly — supply the field explicitly in \
                     the struct literal or make the default terminate"
                ),
                span,
            );
            return;
        }
        let costs = self.compute_default_costs(&nodes, &defaults, &tables);
        for node in &nodes {
            if let Some(&(_, path)) = costs.get(node)
                && path > MAX_DEFAULT_EXPANSION_PATH
                && let Some(default) = defaults.get(node)
            {
                let span = self.deep_literal_span(default, &costs);
                let field = self.default_field_display(*node);
                self.default_expansion_rejected = true;
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!(
                        "field default expansion depth for `{field}` exceeds the limit of \
                         {MAX_DEFAULT_EXPANSION_PATH} expression nodes; supply an explicit \
                         field value or use a simpler initializer"
                    ),
                    span,
                );
                return;
            }
        }
        for root in self.expression_roots(module) {
            let (_, path) = self.expanded_cost(root, &costs, true);
            if path > MAX_DEFAULT_EXPANSION_PATH {
                let span = self.deep_literal_span(root, &costs);
                self.default_expansion_rejected = true;
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!(
                        "expanded expression depth exceeds the limit of \
                         {MAX_DEFAULT_EXPANSION_PATH} expression nodes; supply an explicit \
                         field value or use a simpler initializer"
                    ),
                    span,
                );
                return;
            }
        }
        if let Some(span) = self.first_over_budget_literal(module, &costs) {
            self.default_expansion_rejected = true;
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                format!(
                    "field default expansion size exceeds the module budget of \
                     {MAX_DEFAULT_EXPANSION_NODES} introduced expression nodes; supply \
                     explicit field values or use simpler initializers"
                ),
                span,
            );
        }
    }

    fn default_graph_inputs(
        &self,
        module: &'m Module,
    ) -> (
        Vec<DefaultField>,
        HashMap<DefaultField, &'m Expr>,
        DefaultFieldTables,
    ) {
        let mut nodes = Vec::new();
        let mut defaults = HashMap::new();
        let mut tables: DefaultFieldTables = HashMap::new();
        for structure in &module.structs {
            let Some(symbol) = self.resolution.symbol_at(structure.name.span) else {
                continue;
            };
            tables.insert(
                symbol,
                structure
                    .fields
                    .iter()
                    .map(|field| (field.name.name.clone(), field.default.is_some()))
                    .collect(),
            );
            for (index, field) in structure.fields.iter().enumerate() {
                let Some(default) = &field.default else {
                    continue;
                };
                let node = (symbol, index);
                nodes.push(node);
                defaults.insert(node, default);
            }
        }
        (nodes, defaults, tables)
    }

    /// Iteratively finds the first active selected-default cycle in
    /// declaration order, if any. `active` and `finished` are hash sets, so
    /// membership is O(1); the explicit frame stack is the only path state
    /// searched, and only once when a cycle is reported. Targets are
    /// produced lazily by `next_default_target`, and the search stops at
    /// the first back edge, so dense graphs neither materialize their
    /// adjacency nor flood diagnostics.
    fn find_default_cycle(
        &self,
        nodes: &[DefaultField],
        defaults: &HashMap<DefaultField, &'m Expr>,
        tables: &DefaultFieldTables,
    ) -> Option<(String, SourceSpan)> {
        let mut active: HashSet<DefaultField> = HashSet::new();
        let mut finished: HashSet<DefaultField> = HashSet::new();
        for root in nodes {
            if finished.contains(root) {
                continue;
            }
            let mut stack = vec![self.default_frame(*root, defaults)];
            active.insert(*root);
            while !stack.is_empty() {
                let target_span = {
                    let Some(frame) = stack.last_mut() else {
                        break;
                    };
                    Self::next_default_target(frame, tables)
                };
                let Some((target, span)) = target_span else {
                    let frame = stack.pop().expect("stack checked non-empty");
                    active.remove(&frame.node);
                    finished.insert(frame.node);
                    continue;
                };
                if active.contains(&target) {
                    let position = stack
                        .iter()
                        .position(|frame| frame.node == target)
                        .expect("active field is on the stack");
                    let cycle = self.cycle_path_display(&stack, position, target);
                    return Some((cycle, span));
                }
                if finished.contains(&target) {
                    continue;
                }
                active.insert(target);
                stack.push(self.default_frame(target, defaults));
            }
        }
        None
    }

    /// Formats a cycle segment with at most eight displayed field names:
    /// the whole segment when it is short, otherwise its first four and
    /// last two fields around an ellipsis, plus the closing field.
    fn cycle_path_display(
        &self,
        stack: &[DefaultFrame],
        start: usize,
        target: DefaultField,
    ) -> String {
        let mut names: Vec<String> = Vec::new();
        if stack.len() - start <= 7 {
            for frame in &stack[start..] {
                names.push(self.default_field_display(frame.node));
            }
        } else {
            for frame in &stack[start..start + 4] {
                names.push(self.default_field_display(frame.node));
            }
            names.push("...".to_owned());
            for frame in &stack[stack.len() - 2..] {
                names.push(self.default_field_display(frame.node));
            }
        }
        names.push(self.default_field_display(target));
        names
            .iter()
            .map(|name| {
                if name == "..." {
                    name.clone()
                } else {
                    format!("`{name}`")
                }
            })
            .collect::<Vec<_>>()
            .join(" -> ")
    }

    /// Flattens the struct-literal occurrences in `expr` whose omitted
    /// fields may select defaults, in evaluation traversal order, without
    /// expanding any default. Following evaluated subexpressions only: a
    /// call contributes its callee expression and arguments, never the
    /// callee body, and `old(...)` subtrees are skipped as in purity
    /// checking. The traversal is iterative; `expr` is one source
    /// expression, already parser-bounded.
    fn selected_default_events(&self, expr: &Expr) -> Vec<SelectEvent> {
        let mut events = Vec::new();
        let mut stack = vec![expr];
        while let Some(expr) = stack.pop() {
            match &expr.kind {
                ExprKind::StructLit {
                    type_name, fields, ..
                } => {
                    if let Some(symbol) = self.struct_symbols.get(&type_name.name).copied() {
                        events.push(SelectEvent {
                            symbol,
                            span: expr.span,
                            explicit: fields.iter().map(|field| field.name.name.clone()).collect(),
                        });
                    }
                    for field in fields.iter().rev() {
                        stack.push(&field.value);
                    }
                }
                ExprKind::Unary { operand, .. } => stack.push(operand),
                ExprKind::Binary { left, right, .. } => {
                    stack.push(right);
                    stack.push(left);
                }
                ExprKind::Call { callee, args, .. } => {
                    for arg in args.iter().rev() {
                        stack.push(arg);
                    }
                    stack.push(callee);
                }
                ExprKind::Member { object, .. } => stack.push(object),
                ExprKind::Index { object, index } => {
                    stack.push(index);
                    stack.push(object);
                }
                ExprKind::ArrayLit(elements) => {
                    for element in elements.iter().rev() {
                        stack.push(element);
                    }
                }
                ExprKind::ArrayRepeat { value, .. } => stack.push(value),
                ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => stack.push(inner),
                ExprKind::Propagate(inner) => stack.push(inner),
                ExprKind::IntLit(_)
                | ExprKind::FloatLit(_)
                | ExprKind::BoolLit(_)
                | ExprKind::StringLit(_)
                | ExprKind::Name(_)
                | ExprKind::Old(_) => {}
            }
        }
        events
    }

    fn default_frame(
        &self,
        node: DefaultField,
        defaults: &HashMap<DefaultField, &'m Expr>,
    ) -> DefaultFrame {
        let events = defaults
            .get(&node)
            .map(|expr| self.selected_default_events(expr))
            .unwrap_or_default();
        DefaultFrame {
            node,
            events,
            event_index: 0,
            omitted: None,
        }
    }

    /// Returns the next selected default of `frame`, scanning omitted
    /// fields of one literal at a time and resuming exactly where the
    /// previous call stopped. A dense literal (a wide struct built with
    /// `{}`) therefore costs O(1) state plus the fields actually scanned
    /// to reach the returned target, never a materialized edge list.
    fn next_default_target(
        frame: &mut DefaultFrame,
        tables: &DefaultFieldTables,
    ) -> Option<(DefaultField, SourceSpan)> {
        loop {
            if frame.omitted.is_some() {
                let mut found = None;
                if let Some(scan) = &mut frame.omitted
                    && let Some(fields) = tables.get(&scan.symbol)
                {
                    while scan.next_field < fields.len() {
                        let index = scan.next_field;
                        scan.next_field += 1;
                        let (name, has_default) = &fields[index];
                        if !has_default || scan.explicit.contains(name.as_str()) {
                            continue;
                        }
                        found = Some(((scan.symbol, index), scan.span));
                        break;
                    }
                }
                if let Some(target) = found {
                    return Some(target);
                }
                frame.omitted = None;
                continue;
            }
            if frame.event_index >= frame.events.len() {
                return None;
            }
            let event = frame.events[frame.event_index].clone();
            frame.event_index += 1;
            frame.omitted = Some(OmittedScan {
                symbol: event.symbol,
                span: event.span,
                next_field: 0,
                explicit: event.explicit.into_iter().collect(),
            });
        }
    }

    /// Computes capped expanded `(size, path)` costs for every declared
    /// default by iterative postorder traversal of the (already proven
    /// acyclic) selection graph. Repeated selections reuse the memoized
    /// cost of their target, so a doubling diamond costs one entry per
    /// field instead of an exponentially expanded tree. Costs saturate
    /// just above the budgets, so counting stops growing at overflow.
    fn compute_default_costs(
        &self,
        nodes: &[DefaultField],
        defaults: &HashMap<DefaultField, &'m Expr>,
        tables: &DefaultFieldTables,
    ) -> DefaultCosts {
        let mut costs: DefaultCosts = HashMap::new();
        let mut visiting: HashSet<DefaultField> = HashSet::new();
        for root in nodes {
            if costs.contains_key(root) {
                continue;
            }
            let mut stack = vec![self.default_frame(*root, defaults)];
            visiting.insert(*root);
            while !stack.is_empty() {
                let target = {
                    let Some(frame) = stack.last_mut() else {
                        break;
                    };
                    Self::next_default_target(frame, tables)
                };
                let Some((target, _span)) = target else {
                    let frame = stack.pop().expect("stack checked non-empty");
                    visiting.remove(&frame.node);
                    let cost = defaults
                        .get(&frame.node)
                        .map(|expr| self.expanded_cost(expr, &costs, true))
                        .unwrap_or((0, 0));
                    costs.insert(frame.node, cost);
                    continue;
                };
                if costs.contains_key(&target) || visiting.contains(&target) {
                    continue;
                }
                visiting.insert(target);
                stack.push(self.default_frame(target, defaults));
            }
        }
        costs
    }

    /// Capped expanded `(size, path)` of one source expression: `size`
    /// counts every expression node introduced by substituting selected
    /// defaults (each occurrence separately, via memoized target costs),
    /// and `path` is the longest root-to-leaf node count in the expanded
    /// tree. Recursion follows only this source expression (parser-bounded
    /// depth); selected defaults are accounted through `costs`, never
    /// re-entered. With `expand_selected` false (inside `old(...)`), a
    /// struct literal contributes only its explicit values.
    fn expanded_cost(
        &self,
        expr: &Expr,
        costs: &DefaultCosts,
        expand_selected: bool,
    ) -> (usize, usize) {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => (1, 1),
            ExprKind::Unary { operand, .. } => {
                let (size, path) = self.expanded_cost(operand, costs, expand_selected);
                (
                    cap_expansion_size(size.saturating_add(1)),
                    cap_expansion_path(path.saturating_add(1)),
                )
            }
            ExprKind::Binary { left, right, .. } => {
                let (left_size, left_path) = self.expanded_cost(left, costs, expand_selected);
                let (right_size, right_path) = self.expanded_cost(right, costs, expand_selected);
                (
                    add_expansion_size(add_expansion_size(1, left_size), right_size),
                    cap_expansion_path(left_path.max(right_path).saturating_add(1)),
                )
            }
            ExprKind::Call { callee, args, .. } => {
                let mut size = 1usize;
                let mut path = 1usize;
                for child in std::iter::once(callee.as_ref()).chain(args.iter()) {
                    let (child_size, child_path) =
                        self.expanded_cost(child, costs, expand_selected);
                    size = add_expansion_size(size, child_size);
                    path = path.max(cap_expansion_path(child_path.saturating_add(1)));
                }
                (size, path)
            }
            ExprKind::Member { object, .. } => {
                let (size, path) = self.expanded_cost(object, costs, expand_selected);
                (
                    cap_expansion_size(size.saturating_add(1)),
                    cap_expansion_path(path.saturating_add(1)),
                )
            }
            ExprKind::Index { object, index } => {
                let (object_size, object_path) = self.expanded_cost(object, costs, expand_selected);
                let (index_size, index_path) = self.expanded_cost(index, costs, expand_selected);
                (
                    add_expansion_size(add_expansion_size(1, object_size), index_size),
                    cap_expansion_path(object_path.max(index_path).saturating_add(1)),
                )
            }
            ExprKind::StructLit {
                type_name, fields, ..
            } => {
                let mut size = 1usize;
                let mut path = 1usize;
                for field in fields {
                    let (child_size, child_path) =
                        self.expanded_cost(&field.value, costs, expand_selected);
                    size = add_expansion_size(size, child_size);
                    path = path.max(cap_expansion_path(child_path.saturating_add(1)));
                }
                if expand_selected {
                    for (symbol, index, _default) in self.selected_defaults(type_name, fields) {
                        let (child_size, child_path) =
                            costs.get(&(symbol, index)).copied().unwrap_or((0, 0));
                        size = add_expansion_size(size, child_size);
                        path = path.max(cap_expansion_path(child_path.saturating_add(1)));
                    }
                }
                (size, path)
            }
            ExprKind::ArrayLit(elements) => {
                let mut size = 1usize;
                let mut path = 1usize;
                for element in elements {
                    let (child_size, child_path) =
                        self.expanded_cost(element, costs, expand_selected);
                    size = add_expansion_size(size, child_size);
                    path = path.max(cap_expansion_path(child_path.saturating_add(1)));
                }
                (size, path)
            }
            ExprKind::ArrayRepeat { value, .. } => {
                let (size, path) = self.expanded_cost(value, costs, expand_selected);
                (
                    cap_expansion_size(size.saturating_add(1)),
                    cap_expansion_path(path.saturating_add(1)),
                )
            }
            ExprKind::Old(inner) => {
                let (size, path) = self.expanded_cost(inner, costs, false);
                (
                    cap_expansion_size(size.saturating_add(1)),
                    cap_expansion_path(path.saturating_add(1)),
                )
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) | ExprKind::Propagate(inner) => {
                let (size, path) = self.expanded_cost(inner, costs, expand_selected);
                (
                    cap_expansion_size(size.saturating_add(1)),
                    cap_expansion_path(path.saturating_add(1)),
                )
            }
        }
    }

    /// Finds the first struct literal (in traversal order) whose selected
    /// default pushes the expanded path from `root` over the depth budget,
    /// for diagnosing an over-deep expansion at a relevant literal. Falls
    /// back to `root`'s span when no single literal accounts for it. The
    /// prefix counts expression nodes on the source path from `root`.
    fn deep_literal_span(&self, root: &Expr, costs: &DefaultCosts) -> SourceSpan {
        let mut stack: Vec<(&Expr, usize)> = vec![(root, 0)];
        while let Some((expr, prefix)) = stack.pop() {
            let here = prefix.saturating_add(1);
            match &expr.kind {
                ExprKind::StructLit {
                    type_name, fields, ..
                } => {
                    for (symbol, index, _default) in self.selected_defaults(type_name, fields) {
                        let (_, child_path) =
                            costs.get(&(symbol, index)).copied().unwrap_or((0, 0));
                        if here.saturating_add(child_path) > MAX_DEFAULT_EXPANSION_PATH {
                            return expr.span;
                        }
                    }
                    for field in fields.iter().rev() {
                        stack.push((&field.value, here));
                    }
                }
                ExprKind::Unary { operand, .. } => stack.push((operand, here)),
                ExprKind::Binary { left, right, .. } => {
                    stack.push((right, here));
                    stack.push((left, here));
                }
                ExprKind::Call { callee, args, .. } => {
                    for arg in args.iter().rev() {
                        stack.push((arg, here));
                    }
                    stack.push((callee, here));
                }
                ExprKind::Member { object, .. } => stack.push((object, here)),
                ExprKind::Index { object, index } => {
                    stack.push((index, here));
                    stack.push((object, here));
                }
                ExprKind::ArrayLit(elements) => {
                    for element in elements.iter().rev() {
                        stack.push((element, here));
                    }
                }
                ExprKind::ArrayRepeat { value, .. } => stack.push((value, here)),
                ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => stack.push((inner, here)),
                ExprKind::Propagate(inner) => stack.push((inner, here)),
                ExprKind::IntLit(_)
                | ExprKind::FloatLit(_)
                | ExprKind::BoolLit(_)
                | ExprKind::StringLit(_)
                | ExprKind::Name(_)
                | ExprKind::Old(_) => {}
            }
        }
        root.span
    }

    /// Collects every maximal non-default expression in the module —
    /// invariants, contract clauses, and statement expressions in methods,
    /// functions, and tests — as a root whose expanded path is depth
    /// checked including its surrounding source nodes. Declared defaults
    /// are checked as roots separately, in declaration order. Traversal
    /// follows only source blocks and expressions, both parser-bounded.
    fn expression_roots(&self, module: &'m Module) -> Vec<&'m Expr> {
        let mut roots = Vec::new();
        for structure in &module.structs {
            for invariant in &structure.invariants {
                roots.push(&invariant.expr);
            }
            for method in &structure.methods {
                for clause in &method.contracts {
                    roots.push(&clause.expr);
                }
                self.collect_block_roots(&method.body, &mut roots);
            }
        }
        for function in &module.functions {
            for clause in &function.contracts {
                roots.push(&clause.expr);
            }
            self.collect_block_roots(&function.body, &mut roots);
        }
        for test in &module.tests {
            self.collect_block_roots(&test.body, &mut roots);
        }
        roots
    }

    fn collect_block_roots(&self, block: &'m Block, roots: &mut Vec<&'m Expr>) {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let {
                    value: Some(value), ..
                } => roots.push(value),
                StmtKind::Assign { target, value, .. } => {
                    roots.push(target);
                    roots.push(value);
                }
                StmtKind::Expr(expr) => roots.push(expr),
                StmtKind::Return {
                    value: Some(value), ..
                } => roots.push(value),
                StmtKind::Assert { condition } => roots.push(condition),
                StmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    roots.push(condition);
                    self.collect_block_roots(then_block, roots);
                    if let Some(else_block) = else_block {
                        self.collect_block_roots(else_block, roots);
                    }
                }
                StmtKind::While {
                    condition,
                    invariants,
                    body,
                } => {
                    roots.push(condition);
                    for invariant in invariants {
                        roots.push(&invariant.expr);
                    }
                    self.collect_block_roots(body, roots);
                }
                StmtKind::For {
                    source,
                    invariants,
                    body,
                    ..
                } => {
                    match source {
                        ForSource::Range { start, end } => {
                            roots.push(start);
                            roots.push(end);
                        }
                        ForSource::Value(value) => roots.push(value),
                    }
                    for invariant in invariants {
                        roots.push(&invariant.expr);
                    }
                    self.collect_block_roots(body, roots);
                }
                StmtKind::With { value, body, .. } => {
                    roots.push(value);
                    self.collect_block_roots(body, roots);
                }
                StmtKind::Match { scrutinee, arms } => {
                    roots.push(scrutinee);
                    for arm in arms {
                        self.collect_block_roots(&arm.body, roots);
                    }
                }
                StmtKind::Let { .. }
                | StmtKind::Return { .. }
                | StmtKind::Break
                | StmtKind::Continue => {}
            }
        }
    }

    /// Sums, over every selected-default occurrence in the module, the
    /// capped expanded size of the selected default, counting each
    /// occurrence separately — including occurrences inside declared
    /// defaults and predicates, and at every actual use site. Unrelated
    /// source expressions contribute nothing. Counting stops at the first
    /// literal whose occurrence pushes the total over the module budget,
    /// and that literal's span is returned. Occurrences are visited in
    /// deterministic module order over source expressions only; selected
    /// defaults are accounted through memoized costs, never re-entered.
    fn first_over_budget_literal(
        &self,
        module: &'m Module,
        costs: &DefaultCosts,
    ) -> Option<SourceSpan> {
        let mut total = 0usize;
        for structure in &module.structs {
            for field in &structure.fields {
                if let Some(default) = &field.default
                    && let Some(span) = self.count_expansion_in_expr(default, costs, &mut total)
                {
                    return Some(span);
                }
            }
            for invariant in &structure.invariants {
                if let Some(span) = self.count_expansion_in_expr(&invariant.expr, costs, &mut total)
                {
                    return Some(span);
                }
            }
            for method in &structure.methods {
                if let Some(span) = self.count_expansion_in_function(method, costs, &mut total) {
                    return Some(span);
                }
            }
        }
        for function in &module.functions {
            if let Some(span) = self.count_expansion_in_function(function, costs, &mut total) {
                return Some(span);
            }
        }
        for test in &module.tests {
            if let Some(span) = self.count_expansion_in_block(&test.body, costs, &mut total) {
                return Some(span);
            }
        }
        None
    }

    fn count_expansion_in_function(
        &self,
        function: &'m Function,
        costs: &DefaultCosts,
        total: &mut usize,
    ) -> Option<SourceSpan> {
        for clause in &function.contracts {
            if let Some(span) = self.count_expansion_in_expr(&clause.expr, costs, total) {
                return Some(span);
            }
        }
        self.count_expansion_in_block(&function.body, costs, total)
    }

    fn count_expansion_in_block(
        &self,
        block: &'m Block,
        costs: &DefaultCosts,
        total: &mut usize,
    ) -> Option<SourceSpan> {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let {
                    value: Some(value), ..
                } => {
                    if let Some(span) = self.count_expansion_in_expr(value, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::Assign { target, value, .. } => {
                    if let Some(span) = self.count_expansion_in_expr(target, costs, total) {
                        return Some(span);
                    }
                    if let Some(span) = self.count_expansion_in_expr(value, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::Expr(expr) => {
                    if let Some(span) = self.count_expansion_in_expr(expr, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::Return {
                    value: Some(value), ..
                } => {
                    if let Some(span) = self.count_expansion_in_expr(value, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::Assert { condition } => {
                    if let Some(span) = self.count_expansion_in_expr(condition, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    if let Some(span) = self.count_expansion_in_expr(condition, costs, total) {
                        return Some(span);
                    }
                    if let Some(span) = self.count_expansion_in_block(then_block, costs, total) {
                        return Some(span);
                    }
                    if let Some(else_block) = else_block
                        && let Some(span) = self.count_expansion_in_block(else_block, costs, total)
                    {
                        return Some(span);
                    }
                }
                StmtKind::While {
                    condition,
                    invariants,
                    body,
                } => {
                    if let Some(span) = self.count_expansion_in_expr(condition, costs, total) {
                        return Some(span);
                    }
                    for invariant in invariants {
                        if let Some(span) =
                            self.count_expansion_in_expr(&invariant.expr, costs, total)
                        {
                            return Some(span);
                        }
                    }
                    if let Some(span) = self.count_expansion_in_block(body, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::For {
                    source,
                    invariants,
                    body,
                    ..
                } => {
                    match source {
                        ForSource::Range { start, end } => {
                            if let Some(span) = self.count_expansion_in_expr(start, costs, total) {
                                return Some(span);
                            }
                            if let Some(span) = self.count_expansion_in_expr(end, costs, total) {
                                return Some(span);
                            }
                        }
                        ForSource::Value(value) => {
                            if let Some(span) = self.count_expansion_in_expr(value, costs, total) {
                                return Some(span);
                            }
                        }
                    }
                    for invariant in invariants {
                        if let Some(span) =
                            self.count_expansion_in_expr(&invariant.expr, costs, total)
                        {
                            return Some(span);
                        }
                    }
                    if let Some(span) = self.count_expansion_in_block(body, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::With { value, body, .. } => {
                    if let Some(span) = self.count_expansion_in_expr(value, costs, total) {
                        return Some(span);
                    }
                    if let Some(span) = self.count_expansion_in_block(body, costs, total) {
                        return Some(span);
                    }
                }
                StmtKind::Match { scrutinee, arms } => {
                    if let Some(span) = self.count_expansion_in_expr(scrutinee, costs, total) {
                        return Some(span);
                    }
                    for arm in arms {
                        if let Some(span) = self.count_expansion_in_block(&arm.body, costs, total) {
                            return Some(span);
                        }
                    }
                }
                StmtKind::Let { .. }
                | StmtKind::Return { .. }
                | StmtKind::Break
                | StmtKind::Continue => {}
            }
        }
        None
    }

    fn count_expansion_in_expr(
        &self,
        expr: &Expr,
        costs: &DefaultCosts,
        total: &mut usize,
    ) -> Option<SourceSpan> {
        match &expr.kind {
            ExprKind::StructLit {
                type_name, fields, ..
            } => {
                // Charge this literal's own selections first, in field
                // declaration order, stopping as soon as the budget breaks.
                if let Some(symbol) = self.struct_symbols.get(&type_name.name).copied()
                    && let Some(info) = self.info.struct_by_symbol(symbol)
                    && let Some(defaults) = self.field_defaults.get(&symbol)
                {
                    for (index, field_info) in info.fields.iter().enumerate() {
                        if fields
                            .iter()
                            .any(|field| field.name.name == field_info.name)
                        {
                            continue;
                        }
                        if let Some(Some(_default)) = defaults.get(index).copied() {
                            let size = costs.get(&(symbol, index)).map(|cost| cost.0).unwrap_or(0);
                            *total = add_expansion_size(*total, size);
                            if *total > MAX_DEFAULT_EXPANSION_NODES {
                                return Some(expr.span);
                            }
                        }
                    }
                }
                for field in fields {
                    if let Some(span) = self.count_expansion_in_expr(&field.value, costs, total) {
                        return Some(span);
                    }
                }
                None
            }
            ExprKind::Unary { operand, .. } => self.count_expansion_in_expr(operand, costs, total),
            ExprKind::Binary { left, right, .. } => self
                .count_expansion_in_expr(left, costs, total)
                .or_else(|| self.count_expansion_in_expr(right, costs, total)),
            ExprKind::Call { callee, args, .. } => {
                if let Some(span) = self.count_expansion_in_expr(callee, costs, total) {
                    return Some(span);
                }
                for arg in args {
                    if let Some(span) = self.count_expansion_in_expr(arg, costs, total) {
                        return Some(span);
                    }
                }
                None
            }
            ExprKind::Member { object, .. } => self.count_expansion_in_expr(object, costs, total),
            ExprKind::Index { object, index } => self
                .count_expansion_in_expr(object, costs, total)
                .or_else(|| self.count_expansion_in_expr(index, costs, total)),
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    if let Some(span) = self.count_expansion_in_expr(element, costs, total) {
                        return Some(span);
                    }
                }
                None
            }
            ExprKind::ArrayRepeat { value, .. } => {
                self.count_expansion_in_expr(value, costs, total)
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.count_expansion_in_expr(inner, costs, total)
            }
            ExprKind::Propagate(inner) => self.count_expansion_in_expr(inner, costs, total),
            // `old(...)` contents are capture projections, not evaluated
            // default-producing expressions (see purity checking).
            ExprKind::Old(_)
            | ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => None,
        }
    }

    fn default_field_display(&self, field: DefaultField) -> String {
        let (symbol, index) = field;
        if let Some(info) = self.info.struct_by_symbol(symbol)
            && let Some(field_info) = info.fields.get(index)
        {
            return format!("{}.{}", info.name, field_info.name);
        }
        let name = self
            .resolution
            .symbols()
            .get(symbol)
            .map(|symbol| symbol.name.as_str())
            .unwrap_or("?");
        format!("{name} field {index}")
    }

    fn check_block(&mut self, block: &Block) {
        for statement in &block.statements {
            self.check_statement(statement);
        }
    }

    fn check_loop_invariants(&mut self, invariants: &[yom_ast::InvariantClause]) {
        for invariant in invariants {
            self.check_predicate(&invariant.expr, "loop invariant");
        }
    }

    fn check_statement(&mut self, statement: &Stmt) {
        match &statement.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let annotation = ty
                    .as_ref()
                    .map(|type_expr| self.resolve_type(type_expr, false));
                let value_ty = value.as_ref().map(|value| {
                    // A whole scoped (`with`) owner as an initializer
                    // would move it out of its block (P3.12,
                    // ADR-023): reject with `E2026` at the owner use
                    // (checked through parentheses, which the parser
                    // has already stripped) and infer without the
                    // expected type so no mismatch cascades.
                    if let Some((source, span)) = self.scoped_name(value) {
                        let action = format!(
                            "move scoped resource `{source}` into binding `{}`",
                            name.name
                        );
                        self.error_scoped_transfer(action, span);
                        self.infer_expr(value, None)
                    } else {
                        self.infer_expr(value, annotation)
                    }
                });
                let binding_ty = match annotation {
                    Some(annotation) if annotation.is_error() => Type::Error,
                    Some(_) if value_ty.is_some_and(|ty| ty.is_error()) => Type::Error,
                    Some(annotation) => annotation,
                    None if value_ty.is_none() => {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "uninitialized bindings require a type annotation",
                            statement.span,
                        );
                        Type::Error
                    }
                    None if value_ty == Some(Type::void()) => {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "cannot bind a value of type `void`",
                            value.as_ref().map(|v| v.span).unwrap_or(statement.span),
                        );
                        Type::Error
                    }
                    None => value_ty.unwrap_or(Type::Error),
                };
                if value.is_none() && matches!(annotation, Some(ann) if self.is_resource_ty(ann)) {
                    // ADR-021: every resource binding needs an
                    // initializer at its declaration (even zero-field
                    // types); an uninitialized shell would have no
                    // complete owner to run the hook on. Never lowered.
                    let ty_span = ty.as_ref().map(|ty| ty.span).unwrap_or(statement.span);
                    let binding_display = annotation.map(|ann| self.display_type(ann));
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "resource binding `{}` of type `{}` requires an initializer \
                             at its declaration, such as `var {} = {} {{ ... }}`; \
                             borrow or move an existing owner instead of declaring \
                             an empty shell",
                            name.name,
                            binding_display.as_deref().unwrap_or("?"),
                            name.name,
                            binding_display.as_deref().unwrap_or("?")
                        ),
                        ty_span,
                    );
                } else if !mutable && value.is_none() {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        "immutable bindings require an initializer",
                        name.span,
                    );
                }
                if let Some(symbol) = self.resolution.symbol_at(name.span) {
                    self.local_types.insert(symbol, binding_ty);
                    self.info.record_symbol(symbol, binding_ty);
                }
            }
            StmtKind::Assign { target, op, value } => {
                self.check_assignment(target, *op, value, statement.span);
            }
            StmtKind::Expr(expr) => {
                let _ = self.infer_expr(expr, None);
            }
            StmtKind::Return { value } => match (self.current_return, value) {
                (return_type, _) if return_type.is_error() => {
                    if let Some(value) = value {
                        // Recovery context: the declared return type
                        // already failed (e.g. its resource-storage
                        // annotation), so infer against `Error` to
                        // avoid cascading a second diagnostic.
                        let _ = self.infer_expr(value, Some(Type::Error));
                    }
                }
                (return_type, None) if return_type.is_void() => {}
                (return_type, None) => {
                    let return_display = self.display_type(return_type);
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!("missing return value of type `{return_display}`"),
                        statement.span,
                    );
                }
                (return_type, Some(value)) if return_type.is_void() => {
                    // Returning a whole scoped owner is the more
                    // specific `E2026` (P3.12, ADR-023); otherwise the
                    // ordinary void-return mismatch applies.
                    if let Some((source, span)) = self.scoped_name(value) {
                        let action = format!("return scoped resource `{source}`");
                        self.error_scoped_transfer(action, span);
                        let _ = self.infer_expr(value, None);
                    } else {
                        let value_ty = self.infer_expr(value, None);
                        if !value_ty.is_error() {
                            self.error(
                                DiagnosticCode::TYPE_MISMATCH,
                                "void function cannot return a value",
                                value.span,
                            );
                        }
                    }
                }
                (return_type, Some(value)) => {
                    if let Some((source, span)) = self.scoped_name(value) {
                        let action = format!("return scoped resource `{source}`");
                        self.error_scoped_transfer(action, span);
                        let _ = self.infer_expr(value, None);
                    } else {
                        let _ = self.infer_expr(value, Some(return_type));
                    }
                }
            },
            StmtKind::Assert { condition } => {
                let _ = self.infer_expr(condition, Some(Type::bool()));
            }
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                let _ = self.infer_expr(condition, Some(Type::bool()));
                self.check_block(then_block);
                if let Some(else_block) = else_block {
                    self.check_block(else_block);
                }
            }
            StmtKind::While {
                condition,
                invariants,
                body,
            } => {
                self.infer_expr(condition, Some(Type::bool()));
                self.check_loop_invariants(invariants);
                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
            }
            StmtKind::For {
                name,
                binding_mutable,
                move_source,
                source,
                invariants,
                body,
            } => {
                self.check_for(
                    name,
                    *binding_mutable,
                    *move_source,
                    source,
                    invariants,
                    body,
                    statement.span,
                );
            }
            StmtKind::With { name, value, body } => {
                self.check_with(name, value, body);
            }
            StmtKind::Match { scrutinee, arms } => {
                self.check_match(scrutinee, arms, statement.span);
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    self.error(
                        DiagnosticCode::INVALID_CONTROL_FLOW,
                        "`break` is only allowed inside a `while` or `for` loop",
                        statement.span,
                    );
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.error(
                        DiagnosticCode::INVALID_CONTROL_FLOW,
                        "`continue` is only allowed inside a `while` or `for` loop",
                        statement.span,
                    );
                }
            }
        }
    }

    fn loop_place_root(&self, expr: &Expr) -> Option<SymbolId> {
        match &expr.kind {
            ExprKind::Name(ident) => self.resolution.symbol_at(ident.span).filter(|symbol| {
                matches!(
                    self.resolution
                        .symbols()
                        .get(*symbol)
                        .map(|entry| entry.kind),
                    Some(SymbolKind::Local | SymbolKind::Parameter)
                )
            }),
            ExprKind::Member { object, .. } => self.loop_place_root(object),
            ExprKind::Index { object, .. } => self.loop_place_root(object),
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => self.loop_place_root(inner),
            _ => None,
        }
    }

    fn loop_root_conflict(&mut self, root: SymbolId, exclusive: bool, span: SourceSpan) -> bool {
        let Some(conflict) = self
            .active_loop_borrows
            .iter()
            .find(|borrow| borrow.root == root && (exclusive || borrow.exclusive))
            .cloned()
        else {
            return false;
        };
        if !self.reported_borrow_conflicts.insert((span, root)) {
            return true;
        }
        let name = self
            .resolution
            .symbols()
            .get(root)
            .map(|symbol| symbol.name.clone())
            .unwrap_or_else(|| "<binding>".to_owned());
        let access = if conflict.exclusive {
            "exclusively borrowed"
        } else {
            "borrowed for reading"
        };
        self.diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::CONFLICTING_BORROW,
                format!(
                    "cannot {} `{name}` while `for {}` {access}; finish the loop or use a distinct collection",
                    if exclusive { "mutate or move" } else { "use" },
                    conflict.binding
                ),
            )
            .with_span(span)
            .with_related(RelatedDiagnostic::new(
                format!("`for {}` loop borrow starts here", conflict.binding),
                Some(conflict.span),
            )),
        );
        true
    }

    fn check_loop_root_read(&mut self, symbol: SymbolId, span: SourceSpan) {
        if self
            .active_loop_borrows
            .iter()
            .any(|borrow| borrow.root == symbol && borrow.exclusive)
        {
            let _ = self.loop_root_conflict(symbol, false, span);
        }
    }

    fn check_expr_root_access(&mut self, expr: &Expr, exclusive: bool, span: SourceSpan) -> bool {
        let Some(root) = self.loop_place_root(expr) else {
            return false;
        };
        self.loop_root_conflict(root, exclusive, span)
    }

    fn check_for_move_source(&mut self, expr: &Expr, span: SourceSpan) {
        let expr = match &expr.kind {
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => inner.as_ref(),
            _ => expr,
        };
        match &expr.kind {
            ExprKind::Name(ident) => {
                let Some(symbol) = self.resolution.symbol_at(ident.span) else {
                    return;
                };
                if let Some(binding) = self.loop_bindings.get(&symbol)
                    && !matches!(binding.access, LoopBindingAccess::Owned)
                {
                    self.error(
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot move borrowed loop element `{}` into another `for` source; clone it or use a consuming loop",
                            ident.name
                        ),
                        span,
                    );
                    return;
                }
                if self.scoped_symbols.contains(&symbol) {
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "cannot move scoped resource `{}` as a `for` source; keep it in its `with` suite",
                            ident.name
                        ),
                        span,
                    );
                    return;
                }
                let is_read_parameter = self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .is_some_and(|entry| entry.kind == SymbolKind::Parameter)
                    && self.param_mode_of(symbol) != ParamMode::Take;
                if is_read_parameter {
                    self.error(
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot move out of borrowed parameter `{}` as a `for` source",
                            ident.name
                        ),
                        span,
                    );
                }
            }
            ExprKind::Member { .. } | ExprKind::Index { .. } => self.error(
                DiagnosticCode::USE_AFTER_MOVE,
                "moving a field or element projection as a `for` source is rejected; bind it to a local first",
                span,
            ),
            _ => {}
        }
    }

    fn iterator_for_item(&mut self, ty: Type, span: SourceSpan) -> Option<Type> {
        let trait_symbol = self.ensure_protocol_trait("Iterator", span)?;
        let mut items: Vec<Type> = Vec::new();
        for record in &self.trait_implementations {
            if record.trait_symbol == trait_symbol
                && record.target == ty
                && let Some(item) = record.trait_args.first().copied()
                && !items.contains(&item)
            {
                items.push(item);
            }
        }
        match items.as_slice() {
            [item] => Some(*item),
            [] => None,
            _ => {
                self.error(
                    DiagnosticCode::AMBIGUOUS_METHOD,
                    format!(
                        "`for x in move ...` is ambiguous: `{}` implements `Iterator` for multiple item types",
                        self.display_type(ty)
                    ),
                    span,
                );
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_for(
        &mut self,
        name: &Ident,
        binding_mutable: bool,
        move_source: bool,
        source: &ForSource,
        invariants: &[InvariantClause],
        body: &Block,
        statement_span: SourceSpan,
    ) {
        let mut borrow_root: Option<SymbolId> = None;
        let mut exclusive_root = false;
        let mut conflict = false;
        let (item_ty, kind, next_method) = match source {
            ForSource::Range { start, end } => {
                let start_literal = is_untyped_numeric_literal(start);
                let end_literal = is_untyped_numeric_literal(end);
                let (start_ty, end_ty) = if start_literal && !end_literal {
                    let end_ty = self.infer_expr(end, None);
                    let target = if end_ty.is_integer() {
                        Some(end_ty)
                    } else {
                        None
                    };
                    (self.infer_expr(start, target), end_ty)
                } else {
                    let start_ty = self.infer_expr(start, None);
                    let target = if start_ty.is_integer() {
                        Some(start_ty)
                    } else {
                        None
                    };
                    (start_ty, self.infer_expr(end, target))
                };
                if move_source || binding_mutable {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        "range iteration yields immutable Copy values; remove `mut` or `move` from the `for` header",
                        statement_span,
                    );
                }
                if !start_ty.is_error() && !start_ty.is_integer() {
                    let display = self.display_type(start_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("range start must be an integer, found `{display}`"),
                        start.span,
                    );
                }
                if !end_ty.is_error() && !end_ty.is_integer() {
                    let display = self.display_type(end_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("range end must be an integer, found `{display}`"),
                        end.span,
                    );
                }
                if start_ty.is_integer() && end_ty.is_integer() && start_ty != end_ty {
                    let start_display = self.display_type(start_ty);
                    let end_display = self.display_type(end_ty);
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "range bounds must have the same integer type, found `{start_display}` and `{end_display}`"
                        ),
                        statement_span,
                    );
                }
                let item = if start_ty.is_integer() {
                    start_ty
                } else if end_ty.is_integer() {
                    end_ty
                } else {
                    Type::int()
                };
                (item, ForSourceKind::Range, None)
            }
            ForSource::Value(expr) => {
                let source_ty = self.infer_expr(expr, None);
                let (item, kind, next, hash_key, place_required) = if source_ty.is_error() {
                    (Type::Error, ForSourceKind::List, None, false, false)
                } else if let Type::Array { element, .. } = source_ty {
                    (element.to_type(), ForSourceKind::Array, None, false, true)
                } else if let Some(info) = self.collection_info_of(source_ty) {
                    match info.kind {
                        CollectionKind::List => (
                            info.element().unwrap_or(Type::Error),
                            ForSourceKind::List,
                            None,
                            false,
                            true,
                        ),
                        CollectionKind::Set => (
                            info.element().unwrap_or(Type::Error),
                            ForSourceKind::Set,
                            None,
                            true,
                            true,
                        ),
                        CollectionKind::Map => (
                            info.key().unwrap_or(Type::Error),
                            ForSourceKind::MapKeys,
                            None,
                            true,
                            true,
                        ),
                    }
                } else if let Some(item) = self.iterator_for_item(source_ty, statement_span) {
                    let next = self.resolve_protocol_method_symbol(
                        Protocol::Iterator,
                        source_ty,
                        "next",
                        statement_span,
                    );
                    (item, ForSourceKind::Iterator, next, false, false)
                } else {
                    let display = self.display_type(source_ty);
                    if self.is_iterator_type(source_ty, statement_span) {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!(
                                "`{display}` implements `Iterator`; iterate it with `for x in move it:`"
                            ),
                            statement_span,
                        );
                    } else {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!(
                                "cannot iterate over `{display}`; use a fixed array, `List`, `Map`, `Set`, integer range, or an owned `Iterator`"
                            ),
                            expr.span,
                        );
                    }
                    (Type::Error, ForSourceKind::List, None, false, false)
                };
                if !source_ty.is_error() {
                    if hash_key && binding_mutable && !move_source {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            "cannot mutably iterate Map keys or Set elements; hash keys are immutable while iterated",
                            name.span,
                        );
                    }
                    if move_source {
                        self.check_for_move_source(expr, statement_span);
                    } else if place_required {
                        match self.loop_place_root(expr) {
                            None => self.error(
                                DiagnosticCode::INVALID_OPERATION,
                                "borrowed `for` iteration requires a stable binding or projection as its source; bind the value to a variable first or use `move`",
                                expr.span,
                            ),
                            Some(root) => {
                                if binding_mutable && !self.is_mutable_lvalue(expr) {
                                    self.error(
                                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                        "cannot mutably iterate an immutable or read-only source; use a mutable binding",
                                        statement_span,
                                    );
                                } else {
                                    borrow_root = Some(root);
                                    exclusive_root = binding_mutable && !hash_key;
                                    conflict = self.loop_root_conflict(
                                        root,
                                        exclusive_root,
                                        statement_span,
                                    );
                                }
                            }
                        }
                    } else if kind == ForSourceKind::Iterator && !move_source {
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            "custom `Iterator` iteration requires `move`, for example `for x in move it:`",
                            statement_span,
                        );
                    }
                }
                let _ = hash_key;
                (item, kind, next)
            }
        };
        let mut pushed_borrow = false;
        if let Some(root) = borrow_root
            && !conflict
        {
            self.active_loop_borrows.push(ActiveLoopBorrow {
                root,
                exclusive: exclusive_root,
                binding: name.name.clone(),
                span: name.span,
            });
            pushed_borrow = true;
        }
        let option_type = if kind == ForSourceKind::Iterator && !item_ty.is_error() {
            Some(self.intern_option(item_ty, statement_span))
        } else {
            None
        };
        self.info.record_for_source(
            statement_span,
            ForSourceInfo {
                kind,
                item: item_ty,
                next_method,
                option_type,
            },
        );
        let binding_symbol = self.resolution.symbol_at(name.span);
        if let Some(symbol) = binding_symbol {
            let binding_ty = if item_ty.is_error() {
                Type::Error
            } else {
                item_ty
            };
            self.local_types.insert(symbol, binding_ty);
            self.info.record_symbol(symbol, binding_ty);
            let access = if move_source || kind == ForSourceKind::Range {
                LoopBindingAccess::Owned
            } else if binding_mutable {
                LoopBindingAccess::Mut
            } else {
                LoopBindingAccess::Read
            };
            let copy = item_ty.is_error() || self.info.is_copy_type(item_ty);
            self.loop_bindings
                .insert(symbol, LoopBindingInfo { access, copy });
        }
        self.check_loop_invariants(invariants);
        self.loop_depth += 1;
        self.check_block(body);
        self.loop_depth -= 1;
        if let Some(symbol) = binding_symbol {
            self.loop_bindings.remove(&symbol);
        }
        if pushed_borrow {
            self.active_loop_borrows.pop();
        }
    }

    fn is_iterator_type(&mut self, ty: Type, span: SourceSpan) -> bool {
        let Some(trait_symbol) = self.ensure_protocol_trait("Iterator", span) else {
            return false;
        };
        self.trait_implementations
            .iter()
            .any(|record| record.trait_symbol == trait_symbol && record.target == ty)
    }

    /// Checks a `with` statement (P3.12, ADR-023): the initializer
    /// is evaluated once in the enclosing scope and must be an owned
    /// direct resource — a literal, a call returning one (through
    /// `?` as well), or a transfer from an ordinary owned name
    /// (including a `take` parameter), exactly as for an initialized
    /// local. The mutable scoped symbol is registered before the
    /// suite is checked so whole-owner transfer sites inside the
    /// suite can reject it by resolved identity. Diagnostics:
    ///
    /// * acquiring a whole outer scoped owner is the scoped-transfer
    ///   `E2026` at the source name (the shared check's nested-
    ///   acquisition site);
    /// * a non-resource initializer (ordinary structs — `close`
    ///   method or not — included) is `E2026` at the initializer
    ///   suggesting `let`, and a `void` initializer is `E2026`
    ///   explaining that no resource is produced and suggesting
    ///   calling it separately (this defect is diagnosed before
    ///   the borrowed-source one, so a borrowed non-resource is
    ///   not also a borrowed acquisition);
    /// * acquiring a resource from a read/`mut` parameter or
    ///   receiver is the existing use-after-move `E2001` at the
    ///   source name;
    /// * when checking the initializer already emitted an error, or
    ///   it inferred the error type, no acquisition diagnostic is
    ///   added — the original error (for example `clone(owner)` or
    ///   `owner.close()`, both `E2026` from ADR-021) stands alone,
    ///   even when its recovered type is `void`.
    fn check_with(&mut self, name: &Ident, value: &Expr, body: &Block) {
        let scoped_source = self.scoped_name(value);
        let mark = self.diagnostics.len();
        let init_ty = self.infer_expr(value, None);
        let init_had_error = self
            .diagnostics
            .iter()
            .skip(mark)
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        if let Some((source, span)) = scoped_source {
            let action = format!(
                "move scoped resource `{source}` into another `with` \
                 block for `{}`",
                name.name
            );
            self.error_scoped_transfer(action, span);
        } else if !init_had_error && !init_ty.is_error() {
            // The non-resource defect is diagnosed first: an owned
            // ordinary value would be rejected the same way, so a
            // borrowed non-resource source is not additionally a
            // borrowed-acquisition error. Only a resource-typed
            // borrowed source reaches the `E2001` below.
            if !self.is_resource_ty(init_ty) {
                if init_ty.is_void() {
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "`with` binding `{}` requires a resource \
                             initializer, but the expression produces no \
                             resource (type `void`); call it separately \
                             instead of binding it with `with`",
                            name.name
                        ),
                        value.span,
                    );
                } else {
                    let ty_display = self.display_type(init_ty);
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "`with` binding `{}` requires a resource \
                             initializer, found `{ty_display}`; use \
                             `let {} = ...` for an ordinary value",
                            name.name, name.name
                        ),
                        value.span,
                    );
                }
            } else if let Some((source, span)) = self.borrowed_acquisition_source(value) {
                self.error(
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!(
                        "cannot acquire borrowed resource `{source}` for \
                         `with` binding `{}`; a read or `mut` parameter or \
                         receiver is only borrowed for the call — use \
                         `{source}` directly without `with` instead",
                        name.name
                    ),
                    span,
                );
            }
        }
        let binding_ty = if init_ty.is_error() || init_ty.is_void() {
            // Recovery type: a void (or failed) initializer must not
            // cascade further diagnostics from uses in the suite.
            Type::Error
        } else {
            init_ty
        };
        if let Some(symbol) = self.resolution.symbol_at(name.span) {
            self.local_types.insert(symbol, binding_ty);
            self.info.record_symbol(symbol, binding_ty);
            self.scoped_symbols.insert(symbol);
        }
        self.check_block(body);
    }

    /// Checks a `match` statement (P3.07, ADR-013): the scrutinee is
    /// evaluated once and must be an enum value (`E2005` otherwise);
    /// a non-Copy scrutinee is consumed exactly like `let tmp = expr`
    /// (borrowed parameters and projections are `E2001`); arms must
    /// cover every variant of that enum exactly once under its own
    /// qualifier (missing, repeated, wrong-enum and unknown variants
    /// are `E2022`), with positional bindings matching the payload
    /// arity (`E2010`). Arm bindings are immutable locals typed from
    /// the payload, scoped to their arm by resolution.
    fn check_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], statement_span: SourceSpan) {
        let scrutinee_ty = self.infer_expr(scrutinee, None);
        let enum_symbol = match scrutinee_ty {
            Type::Enum(symbol) => Some(symbol),
            Type::Error => None,
            other => {
                let display = self.display_type(other);
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("`match` requires an enum value, found `{display}`"),
                    scrutinee.span,
                );
                None
            }
        };
        if enum_symbol.is_some() && !self.info.is_copy_type(scrutinee_ty) {
            self.check_match_consumption(scrutinee);
        }
        let mut seen: HashMap<usize, SourceSpan> = HashMap::new();
        for arm in arms {
            let mut qualifier = self
                .resolution
                .symbol_at(arm.enum_name.span)
                .filter(|symbol| {
                    self.resolution
                        .symbols()
                        .get(*symbol)
                        .is_some_and(|info| info.kind == SymbolKind::Enum)
                });
            if let (Some(template), Some(expected)) = (qualifier, enum_symbol)
                && self.info.enum_by_symbol(expected).and_then(|e| e.template) == Some(template)
            {
                qualifier = Some(expected);
            }
            // Fallback `Option`/`Result` arms (ADR-016): only a
            // qualifier with no resolved symbol at all (true absence,
            // shared with construction detection via
            // `is_option_fallback_name`/`is_result_fallback_name`)
            // denotes the matched specialization itself, and only when
            // the scrutinee actually is that specialization.
            // `qualifier` being `None` is NOT enough: the filter above
            // also yields `None` for a resolved non-enum symbol — a
            // parameter, local or match binding named `Option`/`Result`
            // — and that lexical shadow must keep the ordinary
            // `(Some, None)` diagnostic path below (`E2022`, not a
            // fallback arm).
            if qualifier.is_none()
                && let Some(expected) = enum_symbol
                && ((self.is_option_fallback_name(&arm.enum_name)
                    && self.option_payload(expected).is_some())
                    || (self.is_result_fallback_name(&arm.enum_name)
                        && self.result_pair(expected).is_some())
                    || CompilerNominal::lookup(&arm.enum_name.name).is_some_and(|kind| {
                        self.is_fallback_name(&arm.enum_name, kind.name())
                            && self.nominal_symbols.get(&kind) == Some(&expected)
                    })
                    || (self.is_json_error_fallback_name(&arm.enum_name)
                        && self.is_json_error_symbol(expected))
                    || matches!(
                        self.os_fallback_enum_name(&arm.enum_name),
                        Some(os) if self.os_enum_of_symbol(expected) == Some(os)
                    ))
            {
                qualifier = Some(expected);
            }
            // Payload types from the qualifier's own variant when it
            // names one, so bindings keep their types even when the
            // qualifier is the wrong enum for this scrutinee.
            let mut payload_tys: Vec<Type> = Vec::new();
            if let Some(qualifier_symbol) = qualifier
                && let Some(info) = self.info.enum_by_symbol(qualifier_symbol)
                && let Some(variant) = info.variants.iter().find(|v| v.name == arm.variant.name)
            {
                payload_tys = variant
                    .payload
                    .iter()
                    .map(|field| field.ty)
                    .collect::<Vec<_>>();
            }
            match (enum_symbol, qualifier) {
                (Some(expected), Some(actual)) if actual != expected => {
                    let expected_name = self.enum_display_name(expected);
                    let actual_name = self.enum_display_name(actual);
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "match on `{expected_name}` cannot use variant `{}` of enum `{actual_name}`",
                            arm.variant.name
                        ),
                        arm.pattern_span,
                    );
                }
                (Some(expected), Some(_)) => {
                    let expected_name = self.enum_display_name(expected);
                    let variant_index = self.info.enum_by_symbol(expected).and_then(|info| {
                        info.variants
                            .iter()
                            .position(|v| v.name == arm.variant.name)
                    });
                    match variant_index {
                        Some(index) => {
                            if let Some(previous) = seen.get(&index).copied() {
                                let diagnostic = Diagnostic::error(
                                    DiagnosticCode::ENUM_ERROR,
                                    format!(
                                        "duplicate variant `{}` in match on enum `{expected_name}`",
                                        arm.variant.name
                                    ),
                                )
                                .with_span(arm.variant.span)
                                .with_related(
                                    RelatedDiagnostic::new(
                                        format!(
                                            "previous `case` for variant `{}` here",
                                            arm.variant.name
                                        ),
                                        Some(previous),
                                    ),
                                );
                                self.diagnostics.push(diagnostic);
                            } else {
                                seen.insert(index, arm.variant.span);
                            }
                        }
                        None => {
                            self.error(
                                DiagnosticCode::ENUM_ERROR,
                                format!(
                                    "enum `{expected_name}` has no variant `{}`",
                                    arm.variant.name
                                ),
                                arm.variant.span,
                            );
                        }
                    }
                }
                (Some(_), None) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "`{}` is not an enum type; `match` arms must name a variant of the matched enum",
                            arm.enum_name.name
                        ),
                        arm.enum_name.span,
                    );
                }
                (None, _) => {}
            }
            // Arity is judged against the qualifier's variant: the
            // bindings must name every payload field positionally.
            let qualifier_has_variant = qualifier.is_some_and(|symbol| {
                self.info
                    .enum_by_symbol(symbol)
                    .is_some_and(|info| info.variants.iter().any(|v| v.name == arm.variant.name))
            });
            if qualifier_has_variant && arm.bindings.len() != payload_tys.len() {
                let qualifier_name = qualifier
                    .map(|symbol| self.enum_display_name(symbol))
                    .unwrap_or_default();
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "variant `{}` of enum `{qualifier_name}` expects {} binding(s), found {}",
                        arm.variant.name,
                        payload_tys.len(),
                        arm.bindings.len()
                    ),
                    arm.pattern_span,
                );
            }
            for (index, binding) in arm.bindings.iter().enumerate() {
                let binding_ty = payload_tys.get(index).copied().unwrap_or(Type::Error);
                if let Some(symbol) = self.resolution.symbol_at(binding.span) {
                    self.local_types.insert(symbol, binding_ty);
                    self.info.record_symbol(symbol, binding_ty);
                }
            }
            self.check_block(&arm.body);
        }
        if let Some(expected) = enum_symbol
            && let Some(info) = self.info.enum_by_symbol(expected).cloned()
        {
            for (index, variant) in info.variants.iter().enumerate() {
                if !seen.contains_key(&index) {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "non-exhaustive match on enum `{}`: missing variant `{}`",
                            info.name, variant.name
                        ),
                        statement_span,
                    );
                }
            }
        }
    }

    /// Rejects consuming a non-Copy scrutinee that `let tmp = expr`
    /// would refuse to move from: a borrowed (read/`mut`/receiver)
    /// parameter name is `E2001`, and a field/element projection is a
    /// partial move (`E2001`). Owned locals, arm bindings, `take`
    /// parameters and freshly produced temporaries (calls,
    /// constructions, `clone(...)`) consume normally, exactly as a
    /// `let` initializer would (ADR-013).
    fn check_match_consumption(&mut self, scrutinee: &Expr) {
        match &scrutinee.kind {
            ExprKind::Name(ident) => {
                let Some(symbol) = self.resolution.symbol_at(ident.span) else {
                    return;
                };
                let Some(info) = self.resolution.symbols().get(symbol) else {
                    return;
                };
                if info.kind == SymbolKind::Parameter
                    && self.param_mode_of(symbol) != ParamMode::Take
                {
                    self.error(
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot consume borrowed parameter `{}` in `match`; matching a non-Copy enum moves it, so take ownership with a `take` parameter or match `clone({})`",
                            ident.name, ident.name
                        ),
                        scrutinee.span,
                    );
                }
            }
            ExprKind::Member { .. } | ExprKind::Index { .. } => {
                self.error(
                    DiagnosticCode::USE_AFTER_MOVE,
                    "matching a non-Copy enum consumes the whole value; a field or element projection cannot be partially moved — clone it first",
                    scrutinee.span,
                );
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.check_match_consumption(inner);
            }
            _ => {}
        }
    }

    fn check_assignment(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value: &Expr,
        statement_span: SourceSpan,
    ) {
        let target_is_scoped = op == AssignOp::Assign && self.scoped_name(target).is_some();
        let target_ty = self.infer_assignment_target(target, op);
        self.info.record_expr(target.span, target_ty);
        match op {
            AssignOp::Assign => {
                if target_is_scoped {
                    // Whole replacement of a scoped owner is already
                    // reported at the target by
                    // `infer_assignment_target` (P3.12, ADR-023); a
                    // self-assignment reports just the target, so the
                    // right-hand side gets no second scoped-transfer
                    // diagnostic. It is still inferred (with no
                    // expected type) for its own internal checks.
                    let _ = self.infer_expr(value, None);
                } else if let Some((source, span)) = self.scoped_name(value) {
                    let action = format!("move scoped resource `{source}` by assignment");
                    self.error_scoped_transfer(action, span);
                    let _ = self.infer_expr(value, None);
                } else {
                    // An `Error` target type is passed through as the
                    // recovery context (the annotation already failed),
                    // so nested inference does not cascade a second
                    // diagnostic.
                    let _ = self.infer_expr(value, Some(target_ty));
                }
            }
            AssignOp::AddAssign | AssignOp::SubAssign => {
                if !target_ty.is_error() && !target_ty.is_numeric() {
                    let target_display = self.display_type(target_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!(
                            "compound assignment requires a numeric binding, found `{target_display}`"
                        ),
                        statement_span,
                    );
                    let _ = self.infer_expr(value, None);
                } else {
                    let _ = self.infer_expr(value, Some(target_ty));
                }
            }
        }
    }

    fn infer_assignment_target(&mut self, target: &Expr, op: AssignOp) -> Type {
        let _ = self.check_expr_root_access(target, true, target.span);
        match &target.kind {
            ExprKind::Name(ident) => {
                let symbol = self.resolution.symbol_at(ident.span);
                let mut target_ty = Type::Error;
                let mut mutable = false;
                let mut is_self = false;
                if let Some(symbol_id) = symbol {
                    if let Some(info) = self.resolution.symbols().get(symbol_id) {
                        // Mutable bindings: `var` locals and `mut`
                        // parameters (P3.01). The `mut self` receiver is
                        // mutable as a symbol but is still rejected by the
                        // dedicated `is_self` check below, exactly as
                        // before.
                        mutable = info.mutable
                            && matches!(info.kind, SymbolKind::Local | SymbolKind::Parameter);
                        is_self = info.name == "self" && info.kind == SymbolKind::Parameter;
                    }
                    target_ty = self
                        .local_types
                        .get(&symbol_id)
                        .copied()
                        .or_else(|| self.info.symbol_type(symbol_id))
                        .unwrap_or(Type::Error);
                }
                if symbol.is_none() {
                    self.error(
                        DiagnosticCode::UNDEFINED_NAME,
                        format!("undefined name `{}`", ident.name),
                        ident.span,
                    );
                } else if is_self {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        "cannot reassign the receiver `self`; assign to a field instead",
                        ident.span,
                    );
                } else if op == AssignOp::Assign
                    && symbol.is_some_and(|symbol| self.scoped_symbols.contains(&symbol))
                {
                    // ADR-023: a `with` binding is mutable only for
                    // field updates and checked `mut` loans; replacing
                    // the whole owner (a self-assignment included) is
                    // reported here, at the target, with `E2026`.
                    let action = format!("replace scoped resource `{}`", ident.name);
                    self.error_scoped_transfer(action, ident.span);
                } else if op == AssignOp::Assign
                    && self.is_resource_ty(target_ty)
                    && symbol.is_some_and(|symbol| self.param_mode_of(symbol) == ParamMode::Mut)
                {
                    // ADR-021: replacing a whole resource owner through
                    // an exclusive borrow would copy the replacement
                    // back over a live hook owner; deferred until
                    // copy-back supports hooks. Field mutation through
                    // the same borrow stays allowed.
                    let target_display = self.display_type(target_ty);
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "cannot replace resource `{ident_name}` of type \
                             `{target_display}` through a mutable borrow; \
                             assign fields through the borrow, or move the \
                             owner into a local `var` and replace that instead",
                            ident_name = ident.name
                        ),
                        ident.span,
                    );
                } else if !mutable {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        format!("cannot assign to immutable binding `{}`", ident.name),
                        ident.span,
                    );
                }
                target_ty
            }
            ExprKind::Member { object, field } => {
                let object_ty = self.infer_expr(object, None);
                match object_ty {
                    Type::Struct(symbol) => {
                        let field_info = self
                            .info
                            .struct_by_symbol(symbol)
                            .and_then(|info| info.fields.iter().find(|f| f.name == field.name))
                            .cloned();
                        let Some(field_info) = field_info else {
                            self.error(
                                DiagnosticCode::STRUCT_ERROR,
                                format!("struct has no field `{}`", field.name),
                                field.span,
                            );
                            return Type::Error;
                        };
                        let protected = self.report_protected_mutation(target);
                        if !protected && !self.is_mutable_lvalue(object) {
                            self.error(
                                DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                format!(
                                    "cannot assign to field `{}` of an immutable value",
                                    field.name
                                ),
                                target.span,
                            );
                        }
                        field_info.ty
                    }
                    Type::Error => Type::Error,
                    other => {
                        let other_display = self.display_type(other);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("cannot assign to a field of `{other_display}`"),
                            target.span,
                        );
                        Type::Error
                    }
                }
            }
            ExprKind::Index { object, index } => {
                let object_ty = self.infer_expr(object, None);
                let index_ty = self.infer_expr(index, Some(Type::int()));
                if !index_ty.is_error() && !index_ty.is_integer() {
                    let index_display = self.display_type(index_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("array index must be an integer, found `{index_display}`"),
                        index.span,
                    );
                }
                match object_ty {
                    Type::Array { element, .. } => {
                        let protected = self.report_protected_mutation(target);
                        if !protected && !self.is_mutable_lvalue(object) {
                            self.error(
                                DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                "cannot assign to an element of an immutable array",
                                target.span,
                            );
                        }
                        element.to_type()
                    }
                    Type::Error => Type::Error,
                    other => {
                        let other_display = self.display_type(other);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("index assignment is not supported for `{other_display}`"),
                            target.span,
                        );
                        Type::Error
                    }
                }
            }
            _ => {
                self.error(
                    DiagnosticCode::INVALID_OPERATION,
                    "invalid assignment target; expected a name, field, or array element",
                    target.span,
                );
                Type::Error
            }
        }
    }

    /// Reports `E2018` when a mutation path traverses a protected field.
    ///
    /// A field step is protected when its object type is an
    /// invariant-bearing struct. The one authorization is a step whose
    /// object is exactly `self` in a method of that struct: the method's
    /// entry/exit invariant checks then bound the mutation. A same-typed
    /// unrelated value does not gain access merely from `current_self`.
    /// Only projections of `path` itself are walked; reads nested inside
    /// index expressions or call arguments on the path are not mutations
    /// of the path and are ignored. Returns whether a diagnostic was
    /// reported, so callers can skip the ordinary immutability check for
    /// the same path instead of cascading a second diagnostic.
    fn report_protected_mutation(&mut self, path: &Expr) -> bool {
        let Some((field, span)) = self.protected_mutation_violation(path) else {
            return false;
        };
        self.error(
            DiagnosticCode::INVARIANT_MUTATION,
            format!(
                "field `{field}` belongs to an invariant-bearing struct and cannot be mutated outside its methods"
            ),
            span,
        );
        true
    }

    /// Finds the first protected step from the root outward. Recursing
    /// into the object prefix before checking this step preserves that
    /// order without collecting steps. Object types come from
    /// `expr_type`, recorded by the `infer_expr` call each caller already
    /// made on this path, so no inference is repeated here.
    fn protected_mutation_violation(&self, path: &Expr) -> Option<(String, SourceSpan)> {
        match &path.kind {
            ExprKind::Member { object, field } => {
                if let Some(violation) = self.protected_mutation_violation(object) {
                    return Some(violation);
                }
                let Type::Struct(symbol) = self.info.expr_type(object.span)? else {
                    return None;
                };
                let info = self.info.struct_by_symbol(symbol)?;
                if info.has_invariants
                    && !(self.is_self_receiver(object) && self.current_self_struct == Some(symbol))
                {
                    return Some((field.name.clone(), path.span));
                }
                None
            }
            ExprKind::Index { object, .. } => self.protected_mutation_violation(object),
            _ => None,
        }
    }

    fn is_self_receiver(&self, expr: &Expr) -> bool {
        let ExprKind::Name(ident) = &expr.kind else {
            return false;
        };
        self.resolution
            .symbol_at(ident.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))
            .is_some_and(|symbol| symbol.name == "self" && symbol.kind == SymbolKind::Parameter)
    }

    fn is_mutable_lvalue(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Name(ident) => self
                .resolution
                .symbol_at(ident.span)
                .and_then(|symbol| self.resolution.symbols().get(symbol))
                .is_some_and(|symbol| {
                    symbol.mutable
                        && matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter)
                }),
            ExprKind::Member { object, .. } | ExprKind::Index { object, .. } => {
                self.is_mutable_lvalue(object)
            }
            _ => false,
        }
    }

    /// Returns the root binding name when `path` is rooted in a read-only
    /// borrowed parameter (INV-BORROW-1) or a read-only `for` loop binding
    /// (ADR-041). Parameter classification is by parameter mode: a `mut`
    /// parameter (like `mut self`) and an owned `take` parameter may be
    /// pushed to, while a read parameter may not. Loop bindings follow the
    /// same split: `Read` bindings and their projections are immutable,
    /// while `Mut` and owned consuming bindings may be mutated. Owned
    /// locals resolve to `Local` symbols regardless of `let`/`var`, because
    /// `buffer_push` mutates a buffer's contents rather than rebinding
    /// it (so `let b = buffer_new()` may be pushed to).
    /// Projections and indexed paths share their root's binding; reads
    /// nested in index expressions are not part of the path. Any other
    /// root (an owned local, a `clone(...)` or call result, an unresolved
    /// name) returns `None`. Classification uses only the resolved
    /// symbol, so no expression inference is repeated here.
    fn read_only_borrowed_root_name(&self, path: &Expr) -> Option<String> {
        match &path.kind {
            ExprKind::Name(ident) => {
                let symbol_id = self.resolution.symbol_at(ident.span)?;
                let symbol = self.resolution.symbols().get(symbol_id)?;
                let read_parameter = symbol.kind == SymbolKind::Parameter
                    && self.param_mode_of(symbol_id) == ParamMode::Read;
                let read_loop_binding = symbol.kind == SymbolKind::Local
                    && self
                        .loop_bindings
                        .get(&symbol_id)
                        .is_some_and(|binding| binding.access == LoopBindingAccess::Read);
                if read_parameter || read_loop_binding {
                    Some(symbol.name.clone())
                } else {
                    None
                }
            }
            ExprKind::Member { object, .. } | ExprKind::Index { object, .. } => {
                self.read_only_borrowed_root_name(object)
            }
            _ => None,
        }
    }

    /// INV-BORROW-2 whole-root overlap check (P2.26/R1).
    ///
    /// Lowering evaluates subexpressions left to right and only uses an
    /// earlier subexpression's operand after the later siblings have run.
    /// A field/element projection of handle type (struct, array, string or
    /// buffer) lowers to a borrowed temporary holding that part's handle,
    /// so it stays live across the remaining siblings of its enclosing
    /// assignment target, call (receiver or earlier argument), index or
    /// binary expression. If a later sibling mutates the projection's
    /// root binding (a `mut self` method call or `buffer_push`), the
    /// mutation may drop or replace the storage the temporary aliases, so
    /// the pair is rejected with `E2021` at the mutating access, with the
    /// still-live projection as a related location. The entire root
    /// binding is the alias unit (ADR-005 INV-BORROW-2); no per-field
    /// disjointness is attempted.
    ///
    /// Completed reads are not holds: scalar projections copy their value
    /// into a temporary at load time, `clone(...)` and call results are
    /// fresh owned values, a plain name operand is the root's own slot
    /// (a mutating call on the root does not free the root payload), and
    /// reads in earlier statements complete before later statements run.
    /// The mutating operation itself is never in conflict with its own
    /// receiver or first `buffer_push` argument: only pairs with a
    /// strictly later sibling are reported, once per distinct conflict.
    /// This pass runs after inference for the enclosing body, so recorded
    /// expression types classify handle projections without repeating
    /// inference; expressions without a recorded type (already diagnosed
    /// elsewhere) never become holds.
    ///
    /// The mutating call boundary itself is also a mutation point: its
    /// arguments are evaluated into borrowed temporaries before the call
    /// runs, so a `mut self` method (or `buffer_push`) whose root matches
    /// another argument operand's projection root invalidates that
    /// operand when the callee replaces part of the root — for example
    /// `o.replace_with(o.inner)` and `o.inner.set_s_len(o.inner.s)`.
    /// Those pairs are reported at the call, related to the projection
    /// argument; the receiver/target operand itself is excluded.
    fn check_borrow_overlaps_block(&mut self, block: &Block) {
        for statement in &block.statements {
            self.check_borrow_overlaps_statement(statement);
        }
    }

    fn check_borrow_overlaps_statement(&mut self, statement: &Stmt) {
        match &statement.kind {
            StmtKind::Let { value, .. } => {
                if let Some(value) = value {
                    self.check_borrow_overlaps_expr(value);
                }
            }
            StmtKind::Assign { target, value, .. } => {
                self.check_borrow_overlaps_expr(target);
                // The target object chain is evaluated before the RHS and
                // its handle is used by the final store, so it stays live
                // across RHS evaluation. Index expressions inside the
                // target are covered by the expression walk above.
                let held = match &target.kind {
                    ExprKind::Member { object, .. } | ExprKind::Index { object, .. } => {
                        Some(object.as_ref())
                    }
                    _ => None,
                };
                if let Some(object) = held {
                    self.report_mutation_of_held(object, &[value]);
                }
                self.check_borrow_overlaps_expr(value);
            }
            StmtKind::Expr(expr) => self.check_borrow_overlaps_expr(expr),
            StmtKind::Return { value } => {
                if let Some(value) = value {
                    self.check_borrow_overlaps_expr(value);
                }
            }
            StmtKind::Assert { condition } => self.check_borrow_overlaps_expr(condition),
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                self.check_borrow_overlaps_expr(condition);
                self.check_borrow_overlaps_block(then_block);
                if let Some(else_block) = else_block {
                    self.check_borrow_overlaps_block(else_block);
                }
            }
            StmtKind::While {
                condition, body, ..
            } => {
                self.check_borrow_overlaps_expr(condition);
                self.check_borrow_overlaps_block(body);
            }
            StmtKind::For {
                source,
                invariants,
                body,
                ..
            } => {
                match source {
                    ForSource::Range { start, end } => {
                        self.check_borrow_overlaps_expr(start);
                        self.check_borrow_overlaps_expr(end);
                    }
                    ForSource::Value(value) => self.check_borrow_overlaps_expr(value),
                }
                for invariant in invariants {
                    self.check_borrow_overlaps_expr(&invariant.expr);
                }
                self.check_borrow_overlaps_block(body);
            }
            StmtKind::With { value, body, .. } => {
                self.check_borrow_overlaps_expr(value);
                self.check_borrow_overlaps_block(body);
            }
            StmtKind::Match { scrutinee, arms } => {
                self.check_borrow_overlaps_expr(scrutinee);
                for arm in arms {
                    self.check_borrow_overlaps_block(&arm.body);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn check_borrow_overlaps_expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Binary { left, right, .. } => {
                self.report_mutation_of_held(left, &[right.as_ref()]);
                self.check_borrow_overlaps_expr(left);
                self.check_borrow_overlaps_expr(right);
            }
            ExprKind::Call { callee, args, .. } => {
                // Enum construction evaluates and stores each payload
                // argument in turn (like a struct literal), so no
                // argument stays live across a later one.
                if let ExprKind::Member { object, .. } = &callee.kind
                    && (self.enum_construction_symbol(object).is_some()
                        || self.option_fallback_ident(object).is_some()
                        || self.result_fallback_ident(object).is_some()
                        || self.nominal_fallback(object).is_some()
                        || self.os_fallback_enum(object).is_some())
                {
                    for arg in args {
                        self.check_borrow_overlaps_expr(arg);
                    }
                    return;
                }
                // Overlap checks are restricted to the declared arity
                // (review R3.3): extra operands are already reported
                // by the arity `E2010` and must not cascade `E2021`.
                let arity = self
                    .declared_arity(callee)
                    .unwrap_or(args.len())
                    .min(args.len());
                let declared = &args[..arity];
                // Evaluation order: a method receiver is evaluated before
                // the arguments, and every argument operand is used by the
                // call after all arguments have been evaluated. A plain
                // name callee evaluates nothing.
                let mut sequence: Vec<&Expr> = Vec::with_capacity(declared.len() + 1);
                if let ExprKind::Member { object, .. } = &callee.kind {
                    sequence.push(object);
                }
                sequence.extend(declared.iter());
                for (index, earlier) in sequence.iter().enumerate() {
                    self.report_mutation_of_held(earlier, &sequence[index + 1..]);
                }
                match &callee.kind {
                    ExprKind::Name(ident) if self.is_buffer_push_callee(ident) => {
                        self.report_call_boundary_conflicts(expr, callee, declared);
                    }
                    _ => self.report_direct_mode_conflicts(expr, callee, declared),
                }
                self.check_borrow_overlaps_expr(callee);
                for arg in declared {
                    self.check_borrow_overlaps_expr(arg);
                }
            }
            ExprKind::Member { object, .. } => self.check_borrow_overlaps_expr(object),
            ExprKind::Index { object, index } => {
                self.report_mutation_of_held(object, &[index.as_ref()]);
                self.check_borrow_overlaps_expr(object);
                self.check_borrow_overlaps_expr(index);
            }
            ExprKind::Unary { operand, .. } => self.check_borrow_overlaps_expr(operand),
            ExprKind::StructLit { fields, .. } => {
                // Each field value is stored (or deep-copied, for Copy
                // fields) before the next field evaluates, so no field
                // value stays live across a later field.
                for field in fields {
                    self.check_borrow_overlaps_expr(&field.value);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.check_borrow_overlaps_expr(element);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.check_borrow_overlaps_expr(value),
            ExprKind::Old(inner) => self.check_borrow_overlaps_expr(inner),
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.check_borrow_overlaps_expr(inner)
            }
            // `?` itself mutates nothing, but its operand evaluates in
            // place (and may early-return), so overlaps inside it are
            // checked exactly like any other subexpression.
            ExprKind::Propagate(inner) => self.check_borrow_overlaps_expr(inner),
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => {}
        }
    }

    /// Reports `E2021` for each mutation of `held`'s root inside any of
    /// the strictly later sibling expressions.
    fn report_mutation_of_held(&mut self, held: &Expr, later: &[&Expr]) {
        let Some(root) = self.held_operand_root(held) else {
            return;
        };
        for sibling in later {
            let mut mutations = Vec::new();
            self.collect_root_mutations(sibling, &mut mutations);
            for (mutation_root, mutation_span) in mutations {
                if mutation_root == root {
                    self.report_borrow_conflict(root, mutation_span, held.span);
                }
            }
        }
    }

    /// Reports `E2021` when a mutating call's own boundary invalidates a
    /// projection argument of the same root. Arguments are evaluated
    /// before the callee runs, so a `mut self` receiver root (or the
    /// `buffer_push` target root) compared against every other direct
    /// handle-projection operand catches `o.replace_with(o.inner)` and
    /// `o.inner.set_s_len(o.inner.s)`, which have no later sibling. The
    /// receiver/target operand itself is excluded; scalar projections,
    /// `clone(...)` results and disjoint roots never match.
    fn report_call_boundary_conflicts(&mut self, call: &Expr, callee: &Expr, args: &[Expr]) {
        let (boundary_root, first_other) = match &callee.kind {
            ExprKind::Member { object, field }
                if self.is_mut_method_receiver(object, &field.name) =>
            {
                match self.place_root(object) {
                    Some(root) => (root, 0),
                    None => return,
                }
            }
            ExprKind::Name(ident) if self.is_buffer_push_callee(ident) => {
                let Some(first) = args.first() else {
                    return;
                };
                match self.place_root(first) {
                    Some(root) => (root, 1),
                    None => return,
                }
            }
            _ => return,
        };
        for arg in &args[first_other..] {
            if self.held_projection_root(arg) == Some(boundary_root) {
                self.report_borrow_conflict(boundary_root, call.span, arg.span);
            }
        }
    }

    /// Reports `E2021` for competing explicit modes on the same root
    /// within one call (P3.01): the receiver (for methods) and every
    /// argument are held simultaneously for the call, so any pair
    /// sharing a root binding conflicts unless both accesses are
    /// reads. This covers same-root mut/read, mut/mut and move/read
    /// (and move/mut, move/move) in either order, for plain named
    /// bindings and for handle projections held in borrowed
    /// temporaries. Scalar projections are completed copies and fresh
    /// values (`clone(...)`, call results) have no root of their own,
    /// so neither conflicts as a direct entry, preserving the P2.26
    /// controls — but reads performed *inside* any operand expression
    /// (wrapped reads, nested read-call arguments) still count against
    /// a live exclusive operand for the same root (review R2.1). A conflict against
    /// the receiver is reported at the call span (the P2.26 boundary
    /// convention, related to the conflicting operand); a conflict
    /// between arguments is reported at the later operand, related to
    /// the earlier one. Repeated reports for one `(span, root)` are
    /// deduplicated by `report_borrow_conflict`.
    fn report_direct_mode_conflicts(&mut self, call: &Expr, callee: &Expr, args: &[Expr]) {
        struct Entry {
            span: SourceSpan,
            mode: ParamMode,
            root: SymbolId,
            is_receiver: bool,
            operand_index: usize,
        }
        let mut entries: Vec<Entry> = Vec::with_capacity(args.len() + 1);
        // Every root read while evaluating each direct operand
        // (receiver first), with the read occurrence span (review
        // R2.1: wrapped reads such as `x + 0` or `g(n)` count).
        let mut read_roots: Vec<(SymbolId, SourceSpan, usize)> = Vec::new();
        let mut operand_base = 0usize;
        match &callee.kind {
            ExprKind::Member { object, field } => {
                let mode = if let Some(receiver_mode) = self
                    .template_method_receivers
                    .get(&(object.span, field.name.clone()))
                    .copied()
                {
                    match receiver_mode {
                        yom_ast::ReceiverMode::Mut => ParamMode::MutReceiver,
                        yom_ast::ReceiverMode::Value => ParamMode::Read,
                    }
                } else {
                    let Some(method) = self
                        .place_type(object)
                        .and_then(|ty| self.receiver_method(ty, &field.name))
                    else {
                        return;
                    };
                    match method.receiver {
                        Some(yom_ast::ReceiverMode::Mut) => ParamMode::MutReceiver,
                        _ => ParamMode::Read,
                    }
                };
                operand_base = 1;
                self.collect_read_roots(object, 0, &mut read_roots);
                if let Some(root) = self.direct_entry_root(object) {
                    entries.push(Entry {
                        span: object.span,
                        mode,
                        root,
                        is_receiver: true,
                        operand_index: 0,
                    });
                }
            }
            ExprKind::Name(ident) => {
                // Direct mode conflicts are a user-function/method
                // signature rule, extended to the trusted OS
                // operations (ADR-029), whose descriptor signature is
                // projected onto this same ordinary call path. Other
                // builtins are gated here so an invalid builtin call
                // (e.g. `print(mut x, x)`, already `E2010`) does not
                // cascade a spurious `E2021` (review B6).
                let Some(symbol) = self.resolution.symbol_at(ident.span) else {
                    return;
                };
                let callable = self.resolution.symbols().get(symbol).is_some_and(|info| {
                    info.kind == SymbolKind::Function
                        || (info.kind == SymbolKind::Builtin
                            && env_op_from_name(&info.name).is_some())
                });
                if !callable {
                    return;
                }
            }
            _ => return,
        }
        for (arg_index, arg) in args.iter().enumerate() {
            let operand_index = operand_base + arg_index;
            self.collect_read_roots(arg, operand_index, &mut read_roots);
            if let Some(root) = self.direct_entry_root(arg) {
                entries.push(Entry {
                    span: arg.span,
                    mode: argument_mode(arg),
                    root,
                    is_receiver: false,
                    operand_index,
                });
            }
        }
        for (index, earlier) in entries.iter().enumerate() {
            for later in &entries[index + 1..] {
                if earlier.root != later.root {
                    continue;
                }
                if earlier.mode == ParamMode::Read && later.mode == ParamMode::Read {
                    continue;
                }
                if earlier.is_receiver {
                    self.report_borrow_conflict(earlier.root, call.span, later.span);
                } else {
                    self.report_borrow_conflict(earlier.root, later.span, earlier.span);
                }
            }
        }
        // Wrapped reads against explicit modes (R2.1): a read of the
        // root anywhere while evaluating another direct operand
        // conflicts with a live exclusive operand for that root, in
        // either order. The later access is primary (the call span
        // for receiver conflicts, per P2.26), related to the earlier.
        for entry in &entries {
            if !(entry.mode.is_exclusive() || entry.mode == ParamMode::Take) {
                continue;
            }
            for (root, span, operand_index) in &read_roots {
                if *root != entry.root || *operand_index == entry.operand_index {
                    continue;
                }
                // Reads inside the receiver operand itself are the
                // receiver entry's own access, already reported by the
                // entry-pair loop above; do not duplicate it here.
                if !entry.is_receiver
                    && *operand_index == 0
                    && entries
                        .iter()
                        .any(|other| other.is_receiver && other.root == entry.root)
                {
                    continue;
                }
                if entry.is_receiver {
                    self.report_borrow_conflict(entry.root, call.span, *span);
                } else if entry.operand_index < *operand_index {
                    self.report_borrow_conflict(entry.root, *span, entry.span);
                } else {
                    self.report_borrow_conflict(entry.root, entry.span, *span);
                }
            }
        }
    }

    /// Collects `(root, occurrence span, operand index)` for every
    /// read of a local/parameter binding performed while evaluating
    /// `expr` (review R2.1). Plain names count (including inside
    /// binary/index/nested-call expressions); handle-typed projections
    /// count once at the projection; scalar projections are completed
    /// loads and do not count (P2.26), nor do their object chains.
    /// Nested explicit `mut`/`move` operands are not reads — they are
    /// sequential nested effects handled by the held-operand rule, so
    /// `pair(n, bump(mut n))` stays legal under the ADR-009 snapshot.
    /// Fresh call results contribute the reads performed to compute
    /// them, never a root of their own; `clone(...)` is exempt because
    /// its deep copy completes into fresh storage (P2.26 control).
    fn collect_read_roots(
        &self,
        expr: &Expr,
        operand_index: usize,
        out: &mut Vec<(SymbolId, SourceSpan, usize)>,
    ) {
        match &expr.kind {
            ExprKind::Name(ident) => {
                if let Some(symbol) = self.resolution.symbol_at(ident.span)
                    && self.resolution.symbols().get(symbol).is_some_and(|info| {
                        matches!(info.kind, SymbolKind::Local | SymbolKind::Parameter)
                    })
                {
                    out.push((symbol, ident.span, operand_index));
                }
            }
            ExprKind::Member { object, .. } => {
                // Base access counts only for handle projections;
                // computed indices inside the object chain always
                // count as reads (review R3.1), even when the whole
                // projection is a completed scalar load.
                if self.is_handle_projection(expr)
                    && let Some(root) = self.place_root(expr)
                {
                    out.push((root, expr.span, operand_index));
                }
                self.collect_place_indices(object, operand_index, out);
            }
            ExprKind::Index { object, index } => {
                if self.is_handle_projection(expr)
                    && let Some(root) = self.place_root(expr)
                {
                    out.push((root, expr.span, operand_index));
                }
                self.collect_read_roots(index, operand_index, out);
                self.collect_place_indices(object, operand_index, out);
            }
            ExprKind::Unary { operand, .. } => self.collect_read_roots(operand, operand_index, out),
            ExprKind::Binary { left, right, .. } => {
                self.collect_read_roots(left, operand_index, out);
                self.collect_read_roots(right, operand_index, out);
            }
            ExprKind::Call { callee, args, .. } => {
                // `clone(...)` completes a deep copy into fresh storage
                // before any consumer runs, so reads inside it are
                // completed snapshots, not live whole-root accesses
                // (the P2.26 `o.replace_with(clone(o.inner))` control).
                // Other nested calls' argument reads do count.
                if let ExprKind::Name(ident) = &callee.kind
                    && self
                        .resolution
                        .symbol_at(ident.span)
                        .and_then(|symbol| self.resolution.symbols().get(symbol))
                        .is_some_and(|info| {
                            info.kind == SymbolKind::Builtin && info.name == "clone"
                        })
                {
                    return;
                }
                match &callee.kind {
                    ExprKind::Member { object, field } => {
                        // A nested mutating receiver's base access is
                        // the mutation itself (handled by the held rule
                        // against earlier holds), not a read — but
                        // indices computing that receiver place are
                        // genuine reads and still count.
                        if self.is_mut_method_receiver(object, &field.name) {
                            self.collect_place_indices(object, operand_index, out);
                        } else {
                            self.collect_read_roots(object, operand_index, out);
                        }
                    }
                    ExprKind::Name(_) => {}
                    _ => self.collect_read_roots(callee, operand_index, out),
                }
                let nested_arity = self
                    .declared_arity(callee)
                    .unwrap_or(args.len())
                    .min(args.len());
                for (arg_index, arg) in args.iter().enumerate() {
                    if arg_index >= nested_arity {
                        break;
                    }
                    match &arg.kind {
                        ExprKind::MutArg(_) | ExprKind::MoveArg(_) => {}
                        _ => {
                            // `buffer_push`'s target base is a mutation
                            // access (held rule), but indices computing
                            // the target place are reads. Note the
                            // statement-level `buffer_push(buffers[i],
                            // bump_i(mut i))` control stays legal: the
                            // target place (and its index snapshot)
                            // completes before the nested call runs —
                            // only reads *during a live exclusive
                            // operand of an enclosing call* conflict.
                            let is_push_target = arg_index == 0
                                && matches!(&callee.kind, ExprKind::Name(ident) if self.is_buffer_push_callee(ident));
                            if is_push_target {
                                self.collect_place_indices(arg, operand_index, out);
                            } else {
                                self.collect_read_roots(arg, operand_index, out);
                            }
                        }
                    }
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for field in fields {
                    self.collect_read_roots(&field.value, operand_index, out);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.collect_read_roots(element, operand_index, out);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                self.collect_read_roots(value, operand_index, out)
            }
            ExprKind::Old(inner) => self.collect_read_roots(inner, operand_index, out),
            ExprKind::Propagate(inner) => self.collect_read_roots(inner, operand_index, out),
            ExprKind::MutArg(_) | ExprKind::MoveArg(_) => {}
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_) => {}
        }
    }

    /// Collects reads performed *computing a place* (index
    /// expressions along a projection chain) without counting the
    /// base access itself (review R3.1). Used for scalar/completed
    /// projections and for mutating-receiver places, where the base
    /// is a mutation access handled by the held-operand rule but the
    /// indices are genuine reads evaluated during the operand.
    fn collect_place_indices(
        &self,
        expr: &Expr,
        operand_index: usize,
        out: &mut Vec<(SymbolId, SourceSpan, usize)>,
    ) {
        match &expr.kind {
            ExprKind::Index { object, index } => {
                self.collect_read_roots(index, operand_index, out);
                self.collect_place_indices(object, operand_index, out);
            }
            ExprKind::Member { object, .. } => {
                self.collect_place_indices(object, operand_index, out)
            }
            ExprKind::Name(_) => {}
            _ => self.collect_read_roots(expr, operand_index, out),
        }
    }

    /// Root binding of one direct call operand for mode-conflict
    /// purposes: a plain name is its own root; a member/index operand
    /// counts only as a held handle projection (scalar projections
    /// complete at load and are not holds). Any other expression is a
    /// fresh value with no root.
    fn direct_entry_root(&self, expr: &Expr) -> Option<SymbolId> {
        let operand = unwrap_argument(expr);
        match &operand.kind {
            ExprKind::Name(ident) => self.resolution.symbol_at(ident.span),
            ExprKind::Member { .. } | ExprKind::Index { .. } => self.held_projection_root(operand),
            _ => None,
        }
    }

    /// Emits one `E2021` for `(mutation span, root)`, related to the
    /// still-live projection. Repeated detections of the same conflict
    /// at the same mutation span are deduplicated; distinct mutation
    /// locations keep their own diagnostics.
    fn report_borrow_conflict(
        &mut self,
        root: SymbolId,
        mutation_span: SourceSpan,
        held_span: SourceSpan,
    ) {
        if !self.reported_borrow_conflicts.insert((mutation_span, root)) {
            return;
        }
        let root_name = self
            .resolution
            .symbols()
            .get(root)
            .map(|symbol| symbol.name.clone())
            .unwrap_or_else(|| format!("{root}"));
        self.diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::CONFLICTING_BORROW,
                format!(
                    "conflicting access to `{root_name}` while a borrowed part of it is \
                     still in use; use separate statements: finish using the \
                     borrowed value before the mutation, or evaluate the \
                     mutating call first and store its result in a variable"
                ),
            )
            .with_span(mutation_span)
            .with_related(RelatedDiagnostic::new(
                "borrowed value is still in use here",
                Some(held_span),
            )),
        );
    }

    /// Returns the root binding symbol when `expr` is an operand that
    /// stays live across later sibling evaluation (review B2):
    ///
    /// - a field/element projection of handle type (a borrowed temp),
    ///   via `held_projection_root`;
    /// - a plain name of handle type (its slot handle is read only when
    ///   the enclosing operation consumes it, and a later mutation may
    ///   replace/drop the payload it aliases);
    /// - an explicit `mut` operand of any type (an exclusive borrow of
    ///   the slot itself, which later nested effects cannot overlap).
    ///
    /// Plain scalar reads are *not* holds: lowering snapshots them into
    /// a temporary at their evaluation point (see MIR lowering), so
    /// `pair(n, bump(mut n))` legally captures the earlier `n`.
    fn held_operand_root(&self, expr: &Expr) -> Option<SymbolId> {
        let operand = unwrap_argument(expr);
        match &operand.kind {
            ExprKind::Name(_) => {
                // An unconstrained binding may hold a handle across later operands.
                let root = self.place_root(operand)?;
                if self.symbolic_roots.contains(&root) {
                    return Some(root);
                }
                let ty = self.place_type(operand)?;
                if is_handle_type(ty) || argument_mode(expr) == ParamMode::Mut {
                    Some(root)
                } else {
                    None
                }
            }
            ExprKind::Member { .. } | ExprKind::Index { .. } => self.held_projection_root(operand),
            _ => None,
        }
    }

    /// Returns the root binding symbol when `expr` is a field/element
    /// projection of handle type rooted at a name. Scalar projections are
    /// completed copies at load time, so they are not live holds; plain
    /// names are classified by `held_operand_root` instead.
    fn held_projection_root(&self, expr: &Expr) -> Option<SymbolId> {
        if !matches!(expr.kind, ExprKind::Member { .. } | ExprKind::Index { .. }) {
            return None;
        }
        if !self.is_handle_projection(expr) {
            return None;
        }
        self.place_root(expr)
    }

    fn is_handle_projection(&self, expr: &Expr) -> bool {
        self.symbolic_projections.contains(&expr.span)
            || self.info.expr_type(expr.span).is_some_and(is_handle_type)
    }

    /// Returns the root binding symbol of a place expression, following
    /// member/index object links only (index expressions are evaluated
    /// separately and are not part of the outer place).
    fn place_root(&self, expr: &Expr) -> Option<SymbolId> {
        match &expr.kind {
            ExprKind::Name(ident) => self.resolution.symbol_at(ident.span),
            ExprKind::Member { object, .. } | ExprKind::Index { object, .. } => {
                self.place_root(object)
            }
            _ => None,
        }
    }

    fn place_type(&self, expr: &Expr) -> Option<Type> {
        if let Some(ty) = self.info.expr_type(expr.span) {
            return Some(ty);
        }
        if let ExprKind::Name(ident) = &expr.kind
            && let Some(symbol) = self.resolution.symbol_at(ident.span)
        {
            return self
                .local_types
                .get(&symbol)
                .copied()
                .or_else(|| self.info.symbol_type(symbol));
        }
        None
    }

    /// Collects `(root, span)` for every operation inside `expr` that can
    /// mutate or invalidate a root binding during evaluation: `mut
    /// self` method calls, `buffer_push` on its first argument, and any
    /// call with an explicit `mut` (exclusive mutation) or `move`
    /// (ownership transfer) argument rooted at the binding (P3.01).
    /// Plain read arguments and read-only methods cannot mutate their
    /// receiver, so neither counts here.
    fn collect_root_mutations(&self, expr: &Expr, mutations: &mut Vec<(SymbolId, SourceSpan)>) {
        match &expr.kind {
            ExprKind::Call { callee, args, .. } => {
                // Declared-arity truncation (R3.3): mutations from
                // extra operands must not cascade `E2021`.
                let arity = self
                    .declared_arity(callee)
                    .unwrap_or(args.len())
                    .min(args.len());
                let declared = &args[..arity];
                for arg in declared {
                    if argument_mode(arg) != ParamMode::Read
                        && let Some(root) = self.place_root(unwrap_argument(arg))
                    {
                        mutations.push((root, expr.span));
                    }
                }
                match &callee.kind {
                    ExprKind::Member { object, field } => {
                        if self.is_mut_method_receiver(object, &field.name)
                            && let Some(root) = self.place_root(object)
                        {
                            mutations.push((root, expr.span));
                        }
                    }
                    ExprKind::Name(ident) => {
                        if self.is_buffer_push_callee(ident)
                            && let Some(first) = args.first()
                            && let Some(root) = self.place_root(first)
                        {
                            mutations.push((root, expr.span));
                        }
                    }
                    _ => {}
                }
                self.collect_root_mutations(callee, mutations);
                for arg in declared {
                    self.collect_root_mutations(arg, mutations);
                }
            }
            ExprKind::Member { object, .. } => self.collect_root_mutations(object, mutations),
            ExprKind::Index { object, index } => {
                self.collect_root_mutations(object, mutations);
                self.collect_root_mutations(index, mutations);
            }
            ExprKind::Unary { operand, .. } => self.collect_root_mutations(operand, mutations),
            ExprKind::Binary { left, right, .. } => {
                self.collect_root_mutations(left, mutations);
                self.collect_root_mutations(right, mutations);
            }
            ExprKind::StructLit { fields, .. } => {
                for field in fields {
                    self.collect_root_mutations(&field.value, mutations);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.collect_root_mutations(element, mutations);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                self.collect_root_mutations(value, mutations);
            }
            ExprKind::Old(inner) => self.collect_root_mutations(inner, mutations),
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.collect_root_mutations(inner, mutations)
            }
            ExprKind::Propagate(inner) => self.collect_root_mutations(inner, mutations),
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => {}
        }
    }

    fn receiver_method(&self, ty: Type, name: &str) -> Option<&MethodInfo> {
        match ty {
            Type::Struct(id) => self.info.struct_by_symbol(id)?.methods.get(name),
            _ => self.non_struct_methods.get(&ty)?.get(name),
        }
    }

    fn is_mut_method_receiver(&self, object: &Expr, field: &str) -> bool {
        if let Some(receiver_mode) = self
            .template_method_receivers
            .get(&(object.span, field.to_owned()))
        {
            return *receiver_mode == yom_ast::ReceiverMode::Mut;
        }
        self.place_type(object)
            .and_then(|ty| self.receiver_method(ty, field))
            .is_some_and(|method| method.receiver == Some(yom_ast::ReceiverMode::Mut))
    }

    /// Declared argument count for overlap-check truncation (review
    /// R3.3): user functions/methods from signatures, builtins from
    /// their fixed arities, anything else unrestricted (`None`).
    fn declared_arity(&self, callee: &Expr) -> Option<usize> {
        match &callee.kind {
            ExprKind::Name(ident) => {
                let symbol = self.resolution.symbol_at(ident.span)?;
                let info = self.resolution.symbols().get(symbol)?;
                match info.kind {
                    SymbolKind::Function => self
                        .signatures
                        .get(&symbol)
                        .map(|signature| signature.params.len()),
                    // Trusted OS operations take their arity
                    // from the one descriptor table (ADR-029).
                    SymbolKind::Builtin => {
                        if let Some(op) = env_op_from_name(&info.name) {
                            Some(op.modes().len())
                        } else {
                            Some(match info.name.as_str() {
                                "__write_stdout" | "__write_stderr" => 1,
                                "__decode_utf8" | "__encode_utf8" => 1,
                                "print" | "clone" | "buffer_len" | "string_len" | "len"
                                | "to_string" | "discard_result" => 1,
                                "buffer_push" | "buffer_get" | "__byte_at" => 2,
                                "__slice" => 3,
                                _ => 0,
                            })
                        }
                    }
                    _ => None,
                }
            }
            ExprKind::Member { object, field } => {
                if let Some(enum_symbol) = self.enum_construction_symbol(object) {
                    if let Some((decl, _)) = self.enum_templates.get(&enum_symbol) {
                        return decl
                            .variants
                            .iter()
                            .find(|v| v.name.name == field.name)
                            .map(|v| v.payload.len());
                    }
                    return self.info.enum_by_symbol(enum_symbol).and_then(|info| {
                        info.variants
                            .iter()
                            .find(|variant| variant.name == field.name)
                            .map(|variant| variant.payload.len())
                    });
                }
                if self.option_fallback_ident(object).is_some() {
                    return match field.name.as_str() {
                        "Some" => Some(1),
                        "None" => Some(0),
                        _ => None,
                    };
                }
                if self.nominal_fallback(object).is_some() {
                    return Some(0);
                }
                if self.json_error_fallback_ident(object).is_some() {
                    return json_error_variant_arity(&field.name);
                }
                if let Some(os) = self.os_fallback_enum(object) {
                    return os
                        .variants()
                        .iter()
                        .enumerate()
                        .find(|(_, variant)| **variant == field.name.as_str())
                        .map(|(tag, _)| os_variant_payload(os, tag).len());
                }
                if self.result_fallback_ident(object).is_some() {
                    return match field.name.as_str() {
                        // A `void`-success `Ok` is unit (arity 0); the
                        // recorded object type is the interned
                        // specialization when one was checked, and the
                        // `.min(args.len())` truncation at call sites
                        // makes the payload-`Ok` fallback exact too.
                        "Ok" => Some(
                            self.info
                                .expr_type(object.span)
                                .and_then(|ty| self.result_spec_pair(ty))
                                .and_then(|(ok_ty, _)| ok_ty.is_void().then_some(0))
                                .unwrap_or(1),
                        ),
                        "Err" => Some(1),
                        _ => None,
                    };
                }
                // Qualified module calls truncate overlap operands by
                // the exported signature's arity, like local functions.
                if self.module_receiver_symbol(object).is_some() {
                    let placeholder = self.resolution.symbol_at(field.span)?;
                    return self
                        .external_signatures
                        .get(&placeholder)
                        .map(|signature| signature.params.len());
                }
                self.receiver_method(self.place_type(object)?, &field.name)
                    .map(|method| method.params.len())
            }
            _ => None,
        }
    }

    fn is_buffer_push_callee(&self, ident: &Ident) -> bool {
        self.resolution
            .symbol_at(ident.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))
            .is_some_and(|symbol| {
                symbol.kind == SymbolKind::Builtin && symbol.name == "buffer_push"
            })
    }

    fn infer_expr(&mut self, expr: &Expr, expected: Option<Type>) -> Type {
        let actual = self.infer_expr_inner(expr, expected);
        let final_type = match expected {
            Some(expected) if expected.is_error() || actual.is_error() => Type::Error,
            Some(expected) if actual != expected => {
                let expected_display = self.display_type(expected);
                let actual_display = self.display_type(actual);
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("expected `{expected_display}`, found `{actual_display}`"),
                    expr.span,
                );
                Type::Error
            }
            Some(_) => actual,
            None => actual,
        };
        self.info.record_expr(expr.span, final_type);
        final_type
    }

    fn infer_expr_inner(&mut self, expr: &Expr, expected: Option<Type>) -> Type {
        match &expr.kind {
            ExprKind::IntLit(value) => self.infer_int_literal(*value, expected, expr.span),
            ExprKind::FloatLit(value) => self.infer_float_literal(*value, expected, expr.span),
            ExprKind::BoolLit(_) => Type::bool(),
            ExprKind::StringLit(_) => Type::Primitive(Primitive::String),
            ExprKind::Name(_) if self.generic_self_template(expr).is_some() => {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "read a fixed primitive field of `self` in this generic invariant",
                    expr.span,
                );
                Type::Error
            }
            ExprKind::Name(ident) => self.resolve_name_value(ident),
            ExprKind::Unary { op, operand } => self.infer_unary(*op, operand, expected, expr.span),
            ExprKind::Binary { op, left, right } => {
                self.infer_binary(*op, left, right, expected, expr.span)
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => self.infer_call(callee, type_args.as_deref(), args, expr.span, expected),
            ExprKind::Member { object, field } => {
                if let Some(template) = self.generic_self_template(object) {
                    self.info.record_expr(object.span, Type::Struct(template));
                    return self.predicate_field(template, field);
                }
                // `Enum.Variant` construction: the object is the enum
                // type name itself, not a value, so it is never inferred
                // as a name use (which would be `E2010`).
                if let Some(enum_symbol) = self.enum_construction_symbol(object) {
                    return self.infer_user_variant(
                        enum_symbol,
                        object,
                        field,
                        &[],
                        expr.span,
                        expected,
                    );
                }
                if self.option_fallback_ident(object).is_some() {
                    return self.infer_option_construction(object, field, &[], expr.span, expected);
                }
                if self.result_fallback_ident(object).is_some() {
                    return self.infer_result_construction(object, field, &[], expr.span, expected);
                }
                if let Some(kind) = self.nominal_fallback(object) {
                    let enum_symbol = match self.intern_compiler_nominal(kind, object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, &[], expr.span, true);
                }
                if self.json_error_fallback_ident(object).is_some() {
                    let enum_symbol = match self.intern_json_error(object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, &[], expr.span, true);
                }
                if let Some(os) = self.os_fallback_enum(object) {
                    let enum_symbol = match self.intern_os_enum(os, object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, &[], expr.span, true);
                }
                // Member syntax on a bare sealed-owner name is a
                // construction attempt (ADR-029): the sealed types
                // have no members and no constructor, so this is
                // `E2010`, never a forged owner. A *value* of a
                // sealed type falls through to the generic
                // member-access rejection below instead.
                if let Some(sealed_ty) = self.sealed_fallback_type(object) {
                    self.info.record_expr(object.span, sealed_ty);
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!(
                            "`{}` is a sealed compiler-provided type and has no \
                             member `{}`; it cannot be constructed with member \
                             syntax — obtain it from the compiler-provided OS \
                             operations",
                            sealed_ty.name(),
                            field.name
                        ),
                        field.span,
                    );
                    return Type::Error;
                }
                let object_ty = self.infer_expr(object, None);
                match object_ty {
                    Type::Struct(symbol) if self.struct_templates.contains_key(&symbol) => {
                        self.predicate_field(symbol, field)
                    }
                    Type::Struct(symbol) => {
                        let field_ty = self
                            .info
                            .struct_by_symbol(symbol)
                            .and_then(|info| {
                                info.fields
                                    .iter()
                                    .enumerate()
                                    .find(|(_, f)| f.name == field.name)
                            })
                            .map(|(index, f)| (index, f.ty));
                        match field_ty {
                            Some((index, ty)) => {
                                self.info.field_uses.insert(field.span, (symbol, index));
                                ty
                            }
                            None => {
                                self.error(
                                    DiagnosticCode::STRUCT_ERROR,
                                    format!("struct has no field `{}`", field.name),
                                    field.span,
                                );
                                Type::Error
                            }
                        }
                    }
                    Type::Error => Type::Error,
                    other => {
                        let other_display = self.display_type(other);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!(
                                "member access `.{}` is not supported for `{other_display}`",
                                field.name
                            ),
                            expr.span,
                        );
                        Type::Error
                    }
                }
            }
            ExprKind::Index { object, index } => {
                let object_ty = self.infer_expr(object, None);
                let index_ty = self.infer_expr(index, Some(Type::int()));
                if !index_ty.is_error() && !index_ty.is_integer() {
                    let index_display = self.display_type(index_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("array index must be an integer, found `{index_display}`"),
                        index.span,
                    );
                }
                match object_ty {
                    Type::Array { element, .. } => element.to_type(),
                    Type::Error => Type::Error,
                    other => {
                        let other_display = self.display_type(other);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("indexing is not supported for `{other_display}`"),
                            expr.span,
                        );
                        Type::Error
                    }
                }
            }
            ExprKind::StructLit {
                type_name, fields, ..
            } => self.infer_struct_literal(type_name, fields, expr.span, expected),
            ExprKind::ArrayLit(elements) => self.infer_array_literal(elements, expected, expr.span),
            ExprKind::ArrayRepeat { value, count } => {
                self.infer_array_repeat(value, *count, expected, expr.span)
            }
            ExprKind::Old(inner) => self.infer_old(inner, expr.span),
            // Explicit argument modifiers carry no type of their own:
            // the operand is checked with the parameter's expected type.
            // Mode/target validation happens in `check_call_argument`
            // for direct call arguments; any other occurrence is
            // rejected by the parser or the enclosing call check.
            ExprKind::MutArg(operand) | ExprKind::MoveArg(operand) => {
                self.infer_expr(operand, expected)
            }
            ExprKind::Propagate(operand) => self.infer_propagate(operand, expr.span),
        }
    }

    /// Checks postfix Result propagation `operand?` (P3.10, ADR-018).
    ///
    /// The operand is inferred independently (`expected` is never
    /// forwarded to it), so `?` cannot invent a missing constructor
    /// context: `Result.Ok(7)?` without an annotation stays the
    /// construction's `E2006`. Only the compiler-known
    /// `Result[T, E]` specialization qualifies — `Option[T]`, user
    /// enums with lookalike variants and every other type are `E2005`.
    /// The enclosing function's checked return type must be a
    /// `Result[U, E]` with exactly the operand's canonical error type
    /// `E` (success types may differ, including `void`); a void
    /// (test/default), non-`Result` or mismatched-error context is
    /// `E2005`. Consumption mirrors `match` (ADR-013): a non-Copy
    /// operand moves exactly like a match scrutinee, so borrowed
    /// parameters and projections are `E2001`. The result type is the
    /// success payload `T` (possibly `void`, usable only where a void
    /// expression statement is allowed); on a context/type failure the
    /// recovery type suppresses cascaded expected-type mismatches.
    fn infer_propagate(&mut self, operand: &Expr, span: SourceSpan) -> Type {
        let operand_ty = self.infer_expr(operand, None);
        if operand_ty.is_error() {
            return Type::Error;
        }
        let Some((success_ty, err_ty)) = self.result_spec_pair(operand_ty) else {
            let display = self.display_type(operand_ty);
            if self.option_spec_payload(operand_ty).is_some() {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!(
                        "`?` propagates only `Result[T, E]`, found `{display}`; \
                         `Option` has no error to return, so handle absence with `match`"
                    ),
                    span,
                );
            } else {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("`?` requires a `Result[T, E]` value, found `{display}`"),
                    span,
                );
            }
            return Type::Error;
        };
        if !self.info.is_copy_type(operand_ty) {
            self.check_propagate_consumption(operand);
        }
        let return_ty = self.current_return;
        if return_ty.is_error() {
            return success_ty;
        }
        let err_display = self.display_type(err_ty);
        if return_ty.is_void() {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!(
                    "`?` can only propagate from a function returning \
                     `Result[U, {err_display}]`; this context has no enclosing \
                     `Result`-returning function — propagation is not allowed \
                     in tests, field defaults or contracts"
                ),
                span,
            );
            return Type::Error;
        }
        match self.result_spec_pair(return_ty) {
            Some((_, return_err)) if return_err == err_ty => success_ty,
            Some(_) => {
                let return_display = self.display_type(return_ty);
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!(
                        "`?` propagates error type `{err_display}`, but the enclosing \
                         function returns `{return_display}`; the error types must \
                         match exactly, so return `Result[U, {err_display}]`"
                    ),
                    span,
                );
                Type::Error
            }
            None => {
                let return_display = self.display_type(return_ty);
                let operand_display = self.display_type(operand_ty);
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!(
                        "`?` cannot propagate `{operand_display}` from a function \
                         returning `{return_display}`; the enclosing function must \
                         return `Result[U, {err_display}]`"
                    ),
                    span,
                );
                Type::Error
            }
        }
    }

    /// Rejects consuming a non-Copy propagation operand that `match`
    /// would refuse to move from (ADR-018: `?` consumes exactly like a
    /// match scrutinee): a borrowed (read/`mut`/receiver) parameter
    /// name is `E2001`, and a field/element projection is a partial
    /// move (`E2001`). Owned locals, arm bindings, `take` parameters
    /// and fresh temporaries (calls, constructions, `clone(...)`,
    /// nested `?` successes) consume normally; reuse after the move is
    /// reported by ownership validation on the lowered shell move.
    fn check_propagate_consumption(&mut self, operand: &Expr) {
        match &operand.kind {
            ExprKind::Name(ident) => {
                let Some(symbol) = self.resolution.symbol_at(ident.span) else {
                    return;
                };
                let Some(info) = self.resolution.symbols().get(symbol) else {
                    return;
                };
                if info.kind == SymbolKind::Parameter
                    && self.param_mode_of(symbol) != ParamMode::Take
                {
                    self.error(
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot propagate borrowed parameter `{}` with `?`; \
                             propagating a non-Copy result consumes it, so take \
                             ownership with a `take` parameter or propagate \
                             `clone({})?`",
                            ident.name, ident.name
                        ),
                        operand.span,
                    );
                }
            }
            ExprKind::Member { .. } | ExprKind::Index { .. } => {
                self.error(
                    DiagnosticCode::USE_AFTER_MOVE,
                    "`?` consumes the whole result; a field or element projection \
                     cannot be partially moved — clone it first and propagate \
                     the clone",
                    operand.span,
                );
            }
            ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
                self.check_propagate_consumption(inner);
            }
            _ => {}
        }
    }

    fn infer_old(&mut self, inner: &Expr, span: SourceSpan) -> Type {
        if !self.in_ensures {
            self.error(
                DiagnosticCode::INVALID_OLD_CAPTURE,
                "`old(...)` is only allowed in `ensures` clauses",
                span,
            );
            return Type::Error;
        }
        let Some(ty) = self.resolve_old_projection(inner) else {
            return Type::Error;
        };
        if !is_old_capture_scalar(ty) {
            let ty_display = self.display_type(ty);
            self.error(
                DiagnosticCode::INVALID_OLD_CAPTURE,
                format!(
                    "`old(...)` may only capture copyable scalar projections, found `{ty_display}`"
                ),
                span,
            );
            return Type::Error;
        }
        ty
    }

    fn resolve_old_projection(&mut self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Name(ident) => {
                let symbol_id = self.resolution.symbol_at(ident.span)?;
                let entry = self.resolution.symbols().get(symbol_id)?;
                if entry.kind == SymbolKind::Result {
                    self.error(
                        DiagnosticCode::INVALID_OLD_CAPTURE,
                        "`result` is not available inside `old(...)`; capture entry state instead",
                        expr.span,
                    );
                    return None;
                }
                if entry.kind != SymbolKind::Parameter {
                    self.error(
                        DiagnosticCode::INVALID_OLD_CAPTURE,
                        format!(
                            "`old(...)` must reference a parameter or scalar field projection, found `{}`",
                            ident.name
                        ),
                        expr.span,
                    );
                    return None;
                }
                let ty = self
                    .local_types
                    .get(&symbol_id)
                    .copied()
                    .or_else(|| self.info.symbol_type(symbol_id));
                let Some(ty) = ty else {
                    self.error(
                        DiagnosticCode::INVALID_OLD_CAPTURE,
                        format!("cannot determine type of old capture `{}`", ident.name),
                        expr.span,
                    );
                    return None;
                };
                self.info.record_expr(expr.span, ty);
                Some(ty)
            }
            ExprKind::Member { object, field } => {
                let object_ty = self.resolve_old_projection(object)?;
                let Type::Struct(struct_symbol) = object_ty else {
                    let object_display = self.display_type(object_ty);
                    self.error(
                        DiagnosticCode::INVALID_OLD_CAPTURE,
                        format!(
                            "`old(...)` field projection requires a struct parameter, found `{object_display}`"
                        ),
                        expr.span,
                    );
                    return None;
                };
                if self.struct_templates.contains_key(&struct_symbol) {
                    let ty = self.predicate_field(struct_symbol, field);
                    self.info.record_expr(expr.span, ty);
                    return (!ty.is_error()).then_some(ty);
                }
                let field_ty = self
                    .info
                    .struct_by_symbol(struct_symbol)
                    .and_then(|info| info.fields.iter().find(|entry| entry.name == field.name))
                    .map(|entry| entry.ty);
                let Some(ty) = field_ty else {
                    let object_display = self.display_type(object_ty);
                    self.error(
                        DiagnosticCode::INVALID_OLD_CAPTURE,
                        format!(
                            "`old(...)` references unknown field `{}` of `{object_display}`",
                            field.name
                        ),
                        field.span,
                    );
                    return None;
                };
                self.info.record_expr(expr.span, ty);
                Some(ty)
            }
            ExprKind::Old(_) => {
                self.error(
                    DiagnosticCode::INVALID_OLD_CAPTURE,
                    "nested `old(...)` is not allowed",
                    expr.span,
                );
                None
            }
            ExprKind::Call {
                callee,
                args,
                type_args,
            } => {
                // ADR-045: `old(buffer_len(b))` and
                // `old(string_len(p.text))` capture only the entry
                // `int` byte count, evaluated once after the
                // preconditions; the owner itself is never captured.
                if let Some(expected) = self.length_observation_primitive(callee) {
                    return self.resolve_old_length(expr, expected, type_args.is_some(), args);
                }
                if self.conversion_family(callee).is_some()
                    && self.infer_expr(expr, None).is_error()
                {
                    return None;
                }
                self.error(
                    DiagnosticCode::INVALID_OLD_CAPTURE,
                    "calls are not allowed inside `old(...)`",
                    expr.span,
                );
                None
            }
            ExprKind::Propagate(_) => {
                self.error(
                    DiagnosticCode::INVALID_OLD_CAPTURE,
                    "`?` propagation is not allowed inside `old(...)`; capture a \
                     copyable scalar parameter or field projection instead",
                    expr.span,
                );
                None
            }
            _ => {
                self.error(
                    DiagnosticCode::INVALID_OLD_CAPTURE,
                    "`old(...)` only supports copyable scalar parameter or field projections",
                    expr.span,
                );
                None
            }
        }
    }

    /// Resolves one admitted length observation capture (ADR-045):
    /// `old(buffer_len(place))` or `old(string_len(place))`, where
    /// `place` is exactly the ordinary capture shape — a parameter
    /// or receiver name, or a dot-separated field path rooted at
    /// one — read plainly. The result is the entry `int` byte count
    /// only; no owner, loan or result value is captured. Shape,
    /// mode, `result`, nested-`old` and computed-path violations of
    /// the capture itself stay `E2019` (the same code as every other
    /// invalid capture); a well-formed place of the wrong primitive
    /// type reports the ordinary builtin argument mismatch
    /// (`E2005` at the argument), and a malformed call shape
    /// (type arguments, wrong arity) reports the ordinary builtin
    /// arity diagnostic by inferring the call once.
    fn resolve_old_length(
        &mut self,
        expr: &Expr,
        expected: Primitive,
        has_type_args: bool,
        args: &[Expr],
    ) -> Option<Type> {
        if has_type_args || args.len() != 1 {
            let _ = self.infer_expr(expr, None);
            return None;
        }
        let arg = &args[0];
        if matches!(arg.kind, ExprKind::MutArg(_) | ExprKind::MoveArg(_)) {
            self.error(
                DiagnosticCode::INVALID_OLD_CAPTURE,
                "`old(...)` length captures take a plain read of a parameter \
                 or field path; explicit `mut`/`move` arguments are not \
                 capture places",
                arg.span,
            );
            return None;
        }
        let arg_ty = self.resolve_old_projection(arg)?;
        if arg_ty != Type::Primitive(expected) {
            let expected_display = self.display_type(Type::Primitive(expected));
            let actual_display = self.display_type(arg_ty);
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!("expected `{expected_display}`, found `{actual_display}`"),
                arg.span,
            );
            return None;
        }
        self.info.record_expr(expr.span, Type::int());
        Some(Type::int())
    }

    /// Returns the enum symbol when `object` is exactly the enum type
    /// name in an `Enum.Variant` construction, else `None`.
    fn enum_construction_symbol(&self, object: &Expr) -> Option<SymbolId> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        let symbol = self.resolution.symbol_at(ident.span)?;
        self.resolution
            .symbols()
            .get(symbol)
            .is_some_and(|info| info.kind == SymbolKind::Enum)
            .then_some(symbol)
    }

    /// Returns the identifier when `object` is exactly the fallback
    /// `Option` name (ADR-016): spelled `Option`, with no resolved
    /// visible binding (resolution records a symbol for every user
    /// declaration or lexical shadow, and suppresses only this fallback
    /// when nothing is visible) and no user struct/enum type of that
    /// name. A resolved symbol of any kind — local, parameter, module
    /// function/struct/enum or import qualifier — means the name keeps
    /// its ordinary meaning and is never an option construction.
    fn option_fallback_ident<'b>(&self, object: &'b Expr) -> Option<&'b Ident> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        self.is_option_fallback_name(ident).then_some(ident)
    }

    /// Returns the identifier when `object` is exactly the fallback
    /// `Result` name (ADR-016, P3.09), under the same true-absence
    /// rule as [`Self::option_fallback_ident`]. Lowercase contract
    /// `result` never matches: it resolves to its own symbol kind.
    fn result_fallback_ident<'b>(&self, object: &'b Expr) -> Option<&'b Ident> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        self.is_result_fallback_name(ident).then_some(ident)
    }

    /// Returns the identifier when `object` is exactly the fallback
    /// `InputError` name (ADR-020), under the same true-absence rule
    /// as [`Self::option_fallback_ident`]: a lexical binding named
    /// `InputError` (local, parameter, match binding, module function
    /// or import qualifier) wins and is never reinterpreted.
    fn nominal_fallback(&self, object: &Expr) -> Option<CompilerNominal> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        let kind = CompilerNominal::lookup(&ident.name)?;
        self.is_fallback_name(ident, kind.name()).then_some(kind)
    }

    /// Returns whether `ident` is the fallback `InputError` name
    /// (ADR-020): exact spelling, no resolved symbol at all, and no
    /// user struct/enum type of that name (such a declaration is
    /// separately rejected `E2023`).
    fn is_input_error_fallback_name(&self, ident: &Ident) -> bool {
        self.is_fallback_name(ident, "InputError")
    }

    /// Returns the identifier when `object` is exactly the fallback
    /// `JsonError` name (ADR-030), under the same true-absence rule
    /// as [`Self::nominal_fallback`]: a lexical binding
    /// named `JsonError` (local, parameter, match binding, module
    /// function or import qualifier) wins and is never reinterpreted.
    fn json_error_fallback_ident<'b>(&self, object: &'b Expr) -> Option<&'b Ident> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        self.is_json_error_fallback_name(ident).then_some(ident)
    }

    /// Returns whether `ident` is the fallback `JsonError` name
    /// (ADR-030): exact spelling, no resolved symbol at all, and no
    /// user struct/enum type of that name (such a declaration is
    /// separately rejected `E2023`).
    fn is_json_error_fallback_name(&self, ident: &Ident) -> bool {
        self.is_fallback_name(ident, "JsonError")
    }

    /// Returns whether `symbol` is this module's interned `JsonError`.
    fn is_json_error_symbol(&self, symbol: SymbolId) -> bool {
        self.json_error_symbol == Some(symbol)
    }

    /// Returns the OS enum when `object` is exactly a fallback OS
    /// enum name (ADR-029), under the same true-absence rule as
    /// [`Self::nominal_fallback`]: a lexical binding named
    /// `FileError`/`EnvError`/`ProcessError`/`Termination` (local,
    /// parameter, match binding, module function or import
    /// qualifier) wins and is never reinterpreted.
    fn os_fallback_enum(&self, object: &Expr) -> Option<OsEnum> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        self.os_fallback_enum_name(ident)
    }

    /// Returns the OS enum `ident` denotes as a fallback name:
    /// exact spelling, no resolved symbol at all, and no user
    /// struct/enum type of that name (such a declaration is
    /// separately rejected `E2023`). Shared by construction
    /// detection here and the `match` qualifier check in
    /// [`Self::check_match`], whose names are bare identifiers
    /// rather than expressions.
    fn os_fallback_enum_name(&self, ident: &Ident) -> Option<OsEnum> {
        let os = os_enum_from_name(&ident.name)?;
        self.is_fallback_name(ident, os.name()).then_some(os)
    }

    /// Returns the OS enum identity interned as `symbol` in this
    /// checker, if any.
    fn os_enum_of_symbol(&self, symbol: SymbolId) -> Option<OsEnum> {
        self.os_enum_symbols
            .iter()
            .find(|(_, recorded)| **recorded == symbol)
            .map(|(os, _)| *os)
    }

    /// Returns whether `symbol` is this module's interned enum for
    /// `os`.
    fn is_os_enum_symbol(&self, symbol: SymbolId) -> bool {
        self.os_enum_of_symbol(symbol).is_some()
    }

    /// Returns the sealed type `ident` denotes as a fallback name
    /// (ADR-029/ADR-030): exact `Arguments`/`ProcessOutput`/
    /// `JsonValue` spelling, no resolved symbol at all, and no user
    /// struct/enum type of that name (such a declaration is
    /// separately rejected `E2023`). A lexical binding of the same
    /// spelling keeps its ordinary meaning and is never
    /// reinterpreted as the sealed type. This identifies a
    /// *rejected* construction use of the name in value position —
    /// the sealed types have no constructor syntax.
    fn sealed_fallback_type_name(&self, ident: &Ident) -> Option<Type> {
        let ty = sealed_type_from_name(&ident.name)?;
        self.is_fallback_name(ident, &ident.name).then_some(ty)
    }

    /// Returns the sealed type when `object` is exactly a fallback
    /// sealed-owner name (ADR-029/ADR-030), under the same
    /// true-absence rule as [`Self::sealed_fallback_type_name`].
    fn sealed_fallback_type(&self, object: &Expr) -> Option<Type> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        self.sealed_fallback_type_name(ident)
    }

    /// Returns whether `ident` is the fallback `Option` name (ADR-016):
    /// spelled `Option`, with **no resolved symbol at all** in
    /// resolution, and no user struct/enum type of that name. True
    /// absence is essential: a resolved-but-non-enum symbol (a
    /// parameter, local or match binding named `Option` shadowing the
    /// fallback) is not absence — filtering it away and then treating
    /// the qualifier as the fallback would silently reinterpret a
    /// lexical shadow. Shared by construction detection here and the
    /// `match` qualifier check in [`Self::check_match`], whose names
    /// are bare identifiers rather than expressions.
    fn is_option_fallback_name(&self, ident: &Ident) -> bool {
        self.is_fallback_name(ident, "Option")
    }

    /// Returns whether `ident` is the fallback `Result` name
    /// (ADR-016, P3.09), under exactly the rule of
    /// [`Self::is_option_fallback_name`]: a parameter, local or match
    /// binding named `Result`, or a module-level user type named
    /// `Result`, shadows the fallback and is never reinterpreted.
    fn is_result_fallback_name(&self, ident: &Ident) -> bool {
        self.is_fallback_name(ident, "Result")
    }

    /// Shared true-absence test for the compiler-known `Option` and
    /// `Result` fallback names (ADR-016): the exact spelling, no
    /// resolved symbol at all in resolution, and no user struct/enum
    /// type of that name in this module.
    fn is_fallback_name(&self, ident: &Ident, name: &str) -> bool {
        ident.name == name
            && self.resolution.symbol_at(ident.span).is_none()
            && !self.enum_symbols.contains_key(name)
            && !self.struct_symbols.contains_key(name)
    }

    /// Returns the canonical payload type when `symbol` is an interned
    /// `Option[T]` specialization, else `None` (ordinary user enums and
    /// unknown symbols have no option payload).
    fn option_payload(&self, symbol: SymbolId) -> Option<Type> {
        match self.info.builtin_enums.get(&symbol)? {
            (BuiltinEnum::Option(payload), _) => Some(*payload),
            _ => None,
        }
    }

    /// Returns the payload type when `ty` is an `Option[T]` type.
    fn option_spec_payload(&self, ty: Type) -> Option<Type> {
        match ty {
            Type::Enum(symbol) => self.option_payload(symbol),
            _ => None,
        }
    }

    /// Returns the canonical ordered payload pair when `symbol` is an
    /// interned `Result[T, E]` specialization, else `None`. The
    /// success type is `void` exactly for the unit-`Ok` form.
    fn result_pair(&self, symbol: SymbolId) -> Option<(Type, Type)> {
        match self.info.builtin_enums.get(&symbol)? {
            (BuiltinEnum::Result(ok, err), _) => Some((*ok, *err)),
            _ => None,
        }
    }

    /// Returns the ordered payload pair when `ty` is a `Result[T, E]`
    /// type.
    fn result_spec_pair(&self, ty: Type) -> Option<(Type, Type)> {
        match ty {
            Type::Enum(symbol) => self.result_pair(symbol),
            _ => None,
        }
    }

    /// Readable type name using the early nominal table, for naming
    /// interned specializations before `TypeInfo` structs/enums exist.
    fn display_with_nominal(&self, ty: Type) -> String {
        match ty {
            Type::Primitive(primitive) => primitive.name().to_owned(),
            Type::Struct(symbol) | Type::Enum(symbol) => self
                .nominal_names
                .get(&symbol)
                .cloned()
                .unwrap_or_else(|| ty.name()),
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => ty.name(),
            Type::Array { element, length } => {
                format!(
                    "[{}; {length}]",
                    self.display_with_nominal(element.to_type())
                )
            }
            Type::Error => "<error>".to_owned(),
        }
    }

    /// Copyability of a payload type for a (possibly provisional)
    /// specialization flag. Struct and user-enum copyability come from
    /// their checked flags; nested specializations recurse through
    /// their own payload (a finite chain, since each payload type
    /// existed before the specialization wrapping it was interned).
    /// Missing metadata (a struct whose fields are still resolving)
    /// provisionally counts as non-Copy and is corrected by
    /// [`Self::finalize_synthetic_enums`] once all layouts are known.
    fn synthetic_copyable(&self, ty: Type) -> bool {
        match ty {
            Type::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void) => false,
            Type::Primitive(_) => true,
            // Sealed owners are never Copy (ADR-029/ADR-030), so any
            // specialization carrying one is non-Copy too.
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => false,
            Type::Struct(symbol) => self
                .info
                .struct_by_symbol(symbol)
                .is_some_and(|info| info.copyable),
            Type::Enum(symbol) => {
                if self.nominal_symbols.values().any(|&id| id == symbol)
                    || self.is_os_enum_symbol(symbol)
                    || self.is_json_error_symbol(symbol)
                {
                    // Unit variants, or `Termination`'s / `JsonError`'s
                    // `int` payloads: always Copy (ADR-020/029/030).
                    true
                } else if let Some(payload) = self.option_payload(symbol) {
                    self.synthetic_copyable(payload)
                } else if let Some((ok_ty, err_ty)) = self.result_pair(symbol) {
                    // Every *actual* payload must be Copy, regardless
                    // of the active variant (ADR-016): a unit `Ok`
                    // contributes no payload, so `Result[void, E]` is
                    // Copy exactly when `E` is.
                    (ok_ty.is_void() || self.synthetic_copyable(ok_ty))
                        && self.synthetic_copyable(err_ty)
                } else {
                    self.info
                        .enum_by_symbol(symbol)
                        .is_some_and(|info| info.copyable)
                }
            }
            Type::Array { element, .. } => self.synthetic_copyable(element.to_type()),
            Type::Error => true,
        }
    }

    /// Recomputes every interned specialization's `copyable` flag from
    /// now-complete checked metadata. Layout/offsets are slot-based
    /// (ADR-012) and were already exact at intern time.
    fn finalize_synthetic_enums(&mut self) {
        // One rule for both specializations: Copy exactly when every
        // actual payload field of every variant is Copy (a unit
        // variant contributes no fields). Computing it from the
        // recorded variant payloads recurses through nested
        // specializations, so iteration order cannot stale-date an
        // outer flag against an inner one.
        let payloads: Vec<(SymbolId, Vec<Vec<Type>>)> = self
            .synthetic_enum_payloads
            .iter()
            .map(|(symbol, variants)| (*symbol, variants.clone()))
            .collect();
        for (symbol, variants) in payloads {
            let copyable = variants
                .iter()
                .flatten()
                .all(|ty| self.synthetic_copyable(*ty));
            if let Some(info) = self
                .info
                .enums
                .iter_mut()
                .find(|info| info.symbol == symbol)
            {
                info.copyable = copyable;
            }
        }
    }

    /// Interns one concrete synthetic enum specialization (the shared
    /// machinery behind `Option[T]` and `Result[T, E]`, ADR-016): one
    /// synthetic symbol past the resolution table, variants laid out
    /// by the ordinary ADR-012 rules, recorded for the layout pass
    /// and the provisional/final copyability computation. Callers own
    /// the canonical-identity map for their constructor and record
    /// the returned symbol in it. Layout failures are user errors
    /// (`E2006`) that allocate no symbol.
    fn intern_synthetic_enum(
        &mut self,
        name: String,
        variants: Vec<(String, u32, Vec<Type>)>,
        span: SourceSpan,
    ) -> Type {
        let variants_payload: Vec<Vec<Type>> = variants
            .iter()
            .map(|(_, _, payload)| payload.clone())
            .collect();
        let (layout, payload_offset, offsets) = match enum_layout_from_payloads(&variants_payload) {
            Ok(result) => result,
            Err(LayoutCheckError::Layout(message)) => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("type `{name}` has an invalid layout: {message}"),
                    span,
                );
                return Type::Error;
            }
            Err(LayoutCheckError::Cycle { .. }) => {
                // Slot-based enum layout cannot cycle; unreachable in
                // practice, but fail closed with a user diagnostic.
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("type `{name}` has a recursive payload layout"),
                    span,
                );
                return Type::Error;
            }
        };
        let symbol = SymbolId::from_index(self.next_synthetic);
        self.next_synthetic += 1;
        let copyable = variants_payload
            .iter()
            .flatten()
            .all(|ty| self.synthetic_copyable(*ty));
        self.synthetic_enum_payloads
            .insert(symbol, variants_payload.clone());
        self.nominal_names.insert(symbol, name.clone());
        let variant_infos = variants
            .into_iter()
            .zip(offsets.iter())
            .map(
                |((variant_name, discriminant, payload), variant_offsets)| EnumVariantInfo {
                    name: variant_name,
                    discriminant,
                    payload: payload
                        .into_iter()
                        .zip(variant_offsets.iter())
                        .map(|(ty, offset)| EnumPayloadFieldInfo {
                            ty,
                            offset: *offset,
                            span,
                        })
                        .collect(),
                    span,
                },
            )
            .collect();
        self.info.enums.push(EnumInfo {
            template: None,
            symbol,
            name,
            variants: variant_infos,
            copyable,
            payload_offset,
            layout,
        });
        Type::Enum(symbol)
    }

    /// User generic instances also use `intern_synthetic_enum`, but never
    /// acquire a builtin identity. Bind only after successful layout.
    fn intern_builtin_enum(
        &mut self,
        kind: BuiltinEnum,
        name: String,
        variants: Vec<(String, u32, Vec<Type>)>,
        span: SourceSpan,
    ) -> Type {
        let index = self.info.enums.len();
        let ty = self.intern_synthetic_enum(name, variants, span);
        if let Type::Enum(symbol) = ty {
            self.info.builtin_enums.insert(symbol, (kind, index));
        }
        ty
    }

    /// Interns the concrete `Option[payload]` specialization (ADR-016):
    /// each distinct canonical payload gets exactly one synthetic enum
    /// symbol past the resolution table, with `None` (tag 0) and
    /// `Some(T)` (tag 1) variants laid out by the ordinary ADR-012
    /// rules. `void` and error payloads were already diagnosed by the
    /// caller and never intern here.
    fn intern_option(&mut self, payload: Type, span: SourceSpan) -> Type {
        if payload.is_error() {
            return Type::Error;
        }
        if payload.is_void() {
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                "`Option[T]` payload cannot be `void`",
                span,
            );
            return Type::Error;
        }
        // ADR-021 backstop: no synthesized specialization may store a
        // resource, whatever path reached interning. Callers that
        // already diagnosed the payload (annotation resolution,
        // inferred construction) return before calling here.
        if self.reject_resource_storage(payload, span, "an `Option` payload") {
            return Type::Error;
        }
        if let Some(symbol) = self.option_intern.get(&payload).copied() {
            return Type::Enum(symbol);
        }
        let name = format!("Option[{}]", self.display_with_nominal(payload));
        let ty = self.intern_builtin_enum(
            BuiltinEnum::Option(payload),
            name,
            vec![
                ("None".to_owned(), 0, Vec::new()),
                ("Some".to_owned(), 1, vec![payload]),
            ],
            span,
        );
        if let Type::Enum(symbol) = ty {
            self.option_intern.insert(payload, symbol);
        }
        ty
    }

    /// Interns the concrete `Result[ok, err]` specialization
    /// (ADR-016, P3.09): each distinct ordered payload pair gets
    /// exactly one synthetic enum symbol, with `Ok` (tag 0) and
    /// `Err` (tag 1) variants laid out by the ordinary ADR-012
    /// rules. Only the success side may be `void`; then `Ok` is a
    /// unit variant with no payload fields. Error payloads were
    /// already diagnosed by the caller and never intern here.
    fn intern_result(&mut self, ok_ty: Type, err_ty: Type, span: SourceSpan) -> Type {
        if ok_ty.is_error() || err_ty.is_error() {
            return Type::Error;
        }
        if err_ty.is_void() {
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                "`Result[T, E]` error payload cannot be `void`",
                span,
            );
            return Type::Error;
        }
        // ADR-021 backstop (see `intern_option`): neither slot of a
        // synthesized specialization may store a resource.
        if self.reject_resource_storage(ok_ty, span, "a `Result` success payload")
            | self.reject_resource_storage(err_ty, span, "a `Result` error payload")
        {
            return Type::Error;
        }
        if let Some(symbol) = self.result_intern.get(&(ok_ty, err_ty)).copied() {
            return Type::Enum(symbol);
        }
        let name = format!(
            "Result[{}, {}]",
            self.display_with_nominal(ok_ty),
            self.display_with_nominal(err_ty)
        );
        let ok_payload = if ok_ty.is_void() {
            Vec::new()
        } else {
            vec![ok_ty]
        };
        let ty = self.intern_builtin_enum(
            BuiltinEnum::Result(ok_ty, err_ty),
            name,
            vec![
                ("Ok".to_owned(), 0, ok_payload),
                ("Err".to_owned(), 1, vec![err_ty]),
            ],
            span,
        );
        if let Type::Enum(symbol) = ty {
            self.result_intern.insert((ok_ty, err_ty), symbol);
        }
        ty
    }

    /// Intern a compiler-defined unit enum with its own nominal identity.
    fn intern_compiler_nominal(&mut self, kind: CompilerNominal, span: SourceSpan) -> Type {
        if let Some(&symbol) = self.nominal_symbols.get(&kind) {
            return Type::Enum(symbol);
        }
        let variants = kind
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| ((*name).to_owned(), tag as u32, Vec::new()))
            .collect();
        let ty = self.intern_builtin_enum(
            BuiltinEnum::Nominal(kind),
            kind.name().to_owned(),
            variants,
            span,
        );
        if let Type::Enum(symbol) = ty {
            self.nominal_symbols.insert(kind, symbol);
        }
        ty
    }

    /// Interns the one compiler-provided enum for `os` (ADR-029):
    /// `FileError`/`EnvError`/`ProcessError` are unit variants in
    /// the reviewed tag order, and `Termination` is
    /// `Exited(int)`/`Signaled(int)`, hence every OS enum is Copy.
    /// Synthesized on demand alongside `InputError`; there is no
    /// source declaration anywhere.
    fn intern_os_enum(&mut self, os: OsEnum, span: SourceSpan) -> Type {
        if let Some(symbol) = self.os_enum_symbols.get(&os).copied() {
            return Type::Enum(symbol);
        }
        let variants = os
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| ((*name).to_owned(), tag as u32, os_variant_payload(os, tag)))
            .collect();
        let name = os.name().to_owned();
        let ty = self.intern_builtin_enum(BuiltinEnum::Os(os), name, variants, span);
        if let Type::Enum(symbol) = ty {
            self.os_enum_symbols.insert(os, symbol);
        }
        ty
    }

    /// Interns the one compiler-provided `JsonError` enum (ADR-030):
    /// tags 0-5 `InvalidSyntax(int)`, `TrailingData(int)`,
    /// `DuplicateKey(int)`, `InvalidUnicode(int)`,
    /// `LimitExceeded(int)`, `InvalidText(int)`, then unit
    /// `WrongKind`, `NotInteger`, `OutOfRange`. Every payload is
    /// Copy (`int` or none), so the enum is Copy; the ordinary
    /// ADR-012 layout gives the u32 tag at offset 0, the sole `int`
    /// payload at offset 8, size 16 and alignment 8. Synthesized on
    /// demand alongside `InputError`; there is no source declaration
    /// anywhere.
    fn intern_json_error(&mut self, span: SourceSpan) -> Type {
        if let Some(symbol) = self.json_error_symbol {
            return Type::Enum(symbol);
        }
        let variants = JSON_ERROR_VARIANTS
            .iter()
            .enumerate()
            .map(|(tag, name)| {
                (
                    (*name).to_owned(),
                    tag as u32,
                    json_error_variant_payload(tag),
                )
            })
            .collect();
        let ty = self.intern_builtin_enum(
            BuiltinEnum::JsonError,
            "JsonError".to_owned(),
            variants,
            span,
        );
        if let Type::Enum(symbol) = ty {
            self.json_error_symbol = Some(symbol);
        }
        ty
    }

    /// Materializes a canonical type descriptor (ADR-020) with this
    /// checker's own interners, so an imported signature and a local
    /// annotation of the same semantic type share one symbol. Nested
    /// canonical enums materialize recursively (payloads first, via
    /// the ordinary interning calls).
    fn materialize_canonical(&mut self, canonical: &CanonicalType, span: SourceSpan) -> Type {
        match canonical {
            CanonicalType::Primitive(primitive) => Type::Primitive(*primitive),
            CanonicalType::Nominal(kind) => self.intern_compiler_nominal(*kind, span),
            CanonicalType::Os(os) => self.intern_os_enum(*os, span),
            CanonicalType::Arguments => Type::Arguments,
            CanonicalType::ProcessOutput => Type::ProcessOutput,
            CanonicalType::JsonValue => Type::JsonValue,
            CanonicalType::Child => Type::Child,
            CanonicalType::JsonError => self.intern_json_error(span),
            CanonicalType::Option(payload) => {
                let payload_ty = self.materialize_canonical(payload, span);
                self.intern_option(payload_ty, span)
            }
            CanonicalType::Result(success, error) => {
                let success_ty = self.materialize_canonical(success, span);
                let error_ty = self.materialize_canonical(error, span);
                self.intern_result(success_ty, error_ty, span)
            }
            CanonicalType::Array(element, length) => match &**element {
                CanonicalType::Primitive(primitive) => Type::Array {
                    element: ArrayElement::Primitive(*primitive),
                    length: *length,
                },
                // Arrays of non-primitives have no array type in Yom
                // (element restrictions); canonical arrays built by
                // `canonical_type_of` never nest further kinds.
                _ => Type::Error,
            },
        }
    }

    /// Returns the import symbol when `object` is exactly a name that
    /// resolved to an import qualifier (ADR-015), else `None`. Lexical
    /// bindings shadow the qualifier in resolution, so a local receiver
    /// of the same spelling never reaches this path.
    fn module_receiver_symbol(&self, object: &Expr) -> Option<SymbolId> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        let symbol = self.resolution.symbol_at(ident.span)?;
        self.resolution
            .symbols()
            .get(symbol)
            .is_some_and(|info| info.kind == SymbolKind::Module)
            .then_some(symbol)
    }

    /// Checks a qualified module call `qualifier.export(args...)` as an
    /// ordinary direct call (ADR-015): arity `E2010`, argument modes
    /// `E2010`/`E2004`/`E2001` and argument types `E2005` exactly as for
    /// a local function, through the export's checked signature keyed by
    /// the resolver's placeholder symbol. Returns `None` when `object`
    /// is not a module receiver.
    fn infer_module_call(
        &mut self,
        object: &Expr,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
    ) -> Option<Type> {
        let module_symbol = self.module_receiver_symbol(object)?;
        let dotted = self
            .resolution
            .import_path(module_symbol)
            .unwrap_or_else(|| field.name.clone());
        let qualified = format!("{dotted}.{}", field.name);
        // The qualifier itself is never inferred as a value (that would
        // be `E2010`); record the recovery type for span-keyed lookups,
        // exactly like a method callee's recorded error type.
        self.info.record_expr(object.span, Type::Error);
        let placeholder = self.resolution.symbol_at(field.span);
        let signature = placeholder.and_then(|symbol| {
            self.external_signatures
                .get(&symbol)
                .cloned()
                .or_else(|| self.signatures.get(&symbol).cloned())
        });
        let Some(signature) = signature else {
            // Resolution reports missing/private exports (`E2024`)
            // before checking in the driver pipeline; standalone
            // checkers without the external signature fail closed here.
            self.error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!(
                    "module `{dotted}` has no checked public export `{}`",
                    field.name
                ),
                field.span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Some(Type::Error);
        };
        if args.len() != signature.params.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "function `{qualified}` expects {} argument(s), found {}",
                    signature.params.len(),
                    args.len()
                ),
                span,
            );
        }
        for (index, arg) in args.iter().enumerate() {
            let Some(expected) = signature.params.get(index).copied() else {
                let _ = self.infer_expr(arg, None);
                continue;
            };
            let mode = signature
                .param_modes
                .get(index)
                .copied()
                .unwrap_or(ParamMode::Read);
            let param_name = signature
                .param_names
                .get(index)
                .map(String::as_str)
                .unwrap_or("argument");
            self.check_call_argument(arg, mode, Some(expected), param_name, &qualified);
        }
        if let Some(symbol) = placeholder {
            self.info.record_method_target(span, symbol);
        }
        Some(signature.return_type)
    }

    fn enum_display_name(&self, symbol: SymbolId) -> String {
        self.info
            .enum_by_symbol(symbol)
            .map(|info| info.name.clone())
            .or_else(|| {
                self.enum_symbols
                    .iter()
                    .find(|(_, s)| **s == symbol)
                    .map(|(n, _)| n.clone())
            })
            .unwrap_or_else(|| Type::Enum(symbol).name())
    }

    /// Checks one enum construction (`Enum.Variant` bare, or
    /// `Enum.Variant(args...)`): unknown variant `E2022`, arity `E2010`,
    /// payload argument types `E2005` (through the expected-type path).
    fn infer_enum_construction(
        &mut self,
        enum_symbol: SymbolId,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
        _bare: bool,
    ) -> Type {
        let enum_name = self.enum_display_name(enum_symbol);
        let variant = self.info.enum_by_symbol(enum_symbol).and_then(|info| {
            info.variants
                .iter()
                .find(|variant| variant.name == field.name)
                .cloned()
        });
        let Some(variant) = variant else {
            self.error(
                DiagnosticCode::ENUM_ERROR,
                format!("enum `{enum_name}` has no variant `{}`", field.name),
                field.span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Type::Error;
        };
        if args.len() != variant.payload.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "variant `{}` of enum `{enum_name}` expects {} argument(s), found {}",
                    field.name,
                    variant.payload.len(),
                    args.len()
                ),
                span,
            );
        }
        for (index, arg) in args.iter().enumerate() {
            let expected = variant.payload.get(index).map(|field| field.ty);
            // Payload arguments are plain values: explicit `mut`/`move`
            // wrappers are rejected like builtin arguments (`E2010` at
            // the argument span), while the inner operand is still
            // inferred so no further cascade is reported (B2).
            let (operand, spelling) = match &arg.kind {
                ExprKind::MutArg(inner) => (inner.as_ref(), "mut"),
                ExprKind::MoveArg(inner) => (inner.as_ref(), "move"),
                _ => (arg, ""),
            };
            if !spelling.is_empty() {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{enum_name}.{}` does not accept a `{spelling}` argument; enum payload arguments are plain values",
                        field.name
                    ),
                    arg.span,
                );
            }
            let _ = self.infer_expr(operand, expected);
            // Record the wrapper expression itself with the same type so
            // later traversals keyed by span keep the operand's type.
            if !spelling.is_empty()
                && let Some(ty) = self.info.expr_type(operand.span)
            {
                self.info.record_expr(arg.span, ty);
            }
        }
        Type::Enum(enum_symbol)
    }

    /// Checks one fallback option construction (ADR-016):
    /// `Option.Some(expr)` infers its specialization from the argument
    /// when no expected option type is present and checks the argument
    /// against the payload when one is; `Option.None` (bare or with
    /// `()`) always requires a concrete expected `Option[T]` and
    /// reports its absence as `E2006` with annotation guidance. Wrong
    /// arity is `E2010` and payload mismatches are `E2005` through the
    /// ordinary expected-type path, exactly as for enum construction.
    /// No implicit wrapping or unwrapping is ever performed.
    fn infer_option_construction(
        &mut self,
        object: &Expr,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        match field.name.as_str() {
            "Some" => {
                let expected_payload = expected.and_then(|ty| self.option_spec_payload(ty));
                if args.len() != 1 {
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!("`Option.Some` expects 1 argument, found {}", args.len()),
                        span,
                    );
                    for (index, arg) in args.iter().enumerate() {
                        let arg_expected = if index == 0 { expected_payload } else { None };
                        let _ = self.infer_expr(arg, arg_expected);
                    }
                    return match expected {
                        Some(ty) if self.option_spec_payload(ty).is_some() => {
                            self.info.record_expr(object.span, ty);
                            ty
                        }
                        _ => {
                            self.info.record_expr(object.span, Type::Error);
                            Type::Error
                        }
                    };
                }
                let arg = &args[0];
                // Payload arguments are plain values, exactly as for
                // enum construction: explicit `mut`/`move` wrappers are
                // `E2010` while the operand is still inferred.
                let (operand, spelling) = match &arg.kind {
                    ExprKind::MutArg(inner) => (inner.as_ref(), "mut"),
                    ExprKind::MoveArg(inner) => (inner.as_ref(), "move"),
                    _ => (arg, ""),
                };
                if !spelling.is_empty() {
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!(
                            "`Option.Some` does not accept a `{spelling}` argument; \
                             the payload is a plain value"
                        ),
                        arg.span,
                    );
                }
                if let (Some(spec), Some(payload_ty)) = (expected, expected_payload) {
                    let inferred_payload = self.infer_expr(operand, Some(payload_ty));
                    if self.is_resource_ty(payload_ty) || self.is_resource_ty(inferred_payload) {
                        // Unreachable through annotation resolution
                        // (which rejects the payload type itself), but
                        // never let a resource payload flow into a
                        // specialization from expected-type synthesis.
                        self.info.record_expr(object.span, Type::Error);
                        return Type::Error;
                    }
                    if !spelling.is_empty()
                        && let Some(ty) = self.info.expr_type(operand.span)
                    {
                        self.info.record_expr(arg.span, ty);
                    }
                    self.info.record_expr(object.span, spec);
                    return spec;
                }
                let operand_expected = if matches!(expected, Some(Type::Error)) {
                    Some(Type::Error)
                } else {
                    None
                };
                let payload_ty = self.infer_expr(operand, operand_expected);
                if !spelling.is_empty()
                    && let Some(ty) = self.info.expr_type(operand.span)
                {
                    self.info.record_expr(arg.span, ty);
                }
                if payload_ty.is_error() {
                    self.info.record_expr(object.span, Type::Error);
                    return Type::Error;
                }
                if payload_ty.is_void() {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        "`Option.Some` payload cannot be `void`",
                        operand.span,
                    );
                    self.info.record_expr(object.span, Type::Error);
                    return Type::Error;
                }
                // ADR-021: an inferred payload may not store a
                // resource either. With an `Error` expected type the
                // enclosing annotation already reported the storage
                // (single E2026); otherwise diagnose here, at the
                // payload, and intern nothing.
                if self.is_resource_ty(payload_ty) {
                    if !matches!(expected, Some(Type::Error)) {
                        self.error_resource_storage(
                            payload_ty,
                            operand.span,
                            "an `Option` payload",
                        );
                    }
                    self.info.record_expr(object.span, Type::Error);
                    return Type::Error;
                }
                let spec = self.intern_option(payload_ty, object.span);
                self.info.record_expr(object.span, spec);
                spec
            }
            "None" => {
                if !args.is_empty() {
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!("`Option.None` expects 0 arguments, found {}", args.len()),
                        span,
                    );
                    for arg in args {
                        let _ = self.infer_expr(arg, None);
                    }
                }
                match expected {
                    Some(ty) if self.option_spec_payload(ty).is_some() => {
                        self.info.record_expr(object.span, ty);
                        ty
                    }
                    Some(Type::Error) => {
                        self.info.record_expr(object.span, Type::Error);
                        Type::Error
                    }
                    _ => {
                        self.error(
                            DiagnosticCode::UNKNOWN_TYPE,
                            "`Option.None` requires a concrete expected type \
                             `Option[T]`; annotate the binding or context, for \
                             example `let x: Option[int] = Option.None`",
                            span,
                        );
                        self.info.record_expr(object.span, Type::Error);
                        Type::Error
                    }
                }
            }
            other => {
                self.error(
                    DiagnosticCode::ENUM_ERROR,
                    format!(
                        "`Option` has no variant `{other}`; use `Option.Some(value)` \
                         (tag 1) or `Option.None` (tag 0)"
                    ),
                    field.span,
                );
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                self.info.record_expr(object.span, Type::Error);
                Type::Error
            }
        }
    }

    /// Checks one fallback result construction (ADR-016, P3.09):
    /// unlike `Option.Some`, neither `Result.Ok(expr)` nor
    /// `Result.Err(expr)` can infer the specialization alone — the
    /// other payload type is known only from a concrete expected
    /// `Result[T, E]` (annotated binding, assignment, return, field
    /// initializer, ordinary call argument or nested constructor).
    /// Without one the construction is `E2006` with annotation
    /// guidance; no error type is ever assumed and nothing is inferred
    /// from later uses. With one, wrong arity (including `Ok()` for a
    /// non-`void` success and `Ok(expr)` for a `void` success) and
    /// explicit `mut`/`move` payload arguments are `E2010`, payload
    /// mismatches are `E2005` through the ordinary expected-type
    /// path, and unknown variants are `E2022` — exactly as for enum
    /// construction. A plain-value payload argument is still inferred
    /// in every error path so no further cascade is reported.
    fn infer_result_construction(
        &mut self,
        object: &Expr,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        if field.name != "Ok" && field.name != "Err" {
            self.error(
                DiagnosticCode::ENUM_ERROR,
                format!(
                    "`Result` has no variant `{}`; use `Result.Ok(...)` \
                     (tag 0) or `Result.Err(...)` (tag 1)",
                    field.name
                ),
                field.span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            self.info.record_expr(object.span, Type::Error);
            return Type::Error;
        }
        let is_ok = field.name == "Ok";
        let expected_pair = expected.and_then(|ty| self.result_spec_pair(ty));
        let expected_arity = expected_pair.map(|(ok_ty, _)| {
            if is_ok {
                if ok_ty.is_void() { 0 } else { 1 }
            } else {
                1
            }
        });
        let expected_payload = expected_pair.and_then(|(ok_ty, err_ty)| {
            if is_ok {
                if ok_ty.is_void() { None } else { Some(ok_ty) }
            } else {
                Some(err_ty)
            }
        });
        // Without a context `Err` still unambiguously takes one
        // argument and `Ok` at most one (zero only for `void`); a
        // clearly wrong count is `E2010` alone, with no missing-context
        // cascade.
        let arity_bad = match expected_arity {
            Some(expected_count) => args.len() != expected_count,
            None => {
                if is_ok {
                    args.len() > 1
                } else {
                    args.len() != 1
                }
            }
        };
        if arity_bad {
            let message = match expected_arity {
                Some(expected_count) => format!(
                    "`Result.{}` expects {} argument(s), found {}",
                    field.name,
                    expected_count,
                    args.len()
                ),
                None if is_ok => format!(
                    "`Result.Ok` expects at most 1 argument, found {}",
                    args.len()
                ),
                None => format!("`Result.Err` expects 1 argument, found {}", args.len()),
            };
            self.error(DiagnosticCode::INVALID_CALL, message, span);
            for (index, arg) in args.iter().enumerate() {
                let arg_expected = if index == 0 { expected_payload } else { None };
                let _ = self.infer_expr(arg, arg_expected);
            }
            return match expected {
                Some(ty) if expected_pair.is_some() => {
                    self.info.record_expr(object.span, ty);
                    ty
                }
                _ => {
                    self.info.record_expr(object.span, Type::Error);
                    Type::Error
                }
            };
        }
        let mut mode_error = false;
        if let Some(arg) = args.first() {
            // Payload arguments are plain values, exactly as for enum
            // and option construction: explicit `mut`/`move` wrappers
            // are `E2010` while the operand is still inferred.
            let (operand, spelling) = match &arg.kind {
                ExprKind::MutArg(inner) => (inner.as_ref(), "mut"),
                ExprKind::MoveArg(inner) => (inner.as_ref(), "move"),
                _ => (arg, ""),
            };
            if !spelling.is_empty() {
                mode_error = true;
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`Result.{}` does not accept a `{spelling}` argument; \
                         the payload is a plain value",
                        field.name
                    ),
                    arg.span,
                );
            }
            let payload_expected = expected_payload.or(if matches!(expected, Some(Type::Error)) {
                Some(Type::Error)
            } else {
                None
            });
            let _ = self.infer_expr(operand, payload_expected);
            if !spelling.is_empty()
                && let Some(ty) = self.info.expr_type(operand.span)
            {
                self.info.record_expr(arg.span, ty);
            }
        }
        if let Some(ty) = expected
            && expected_pair.is_some()
        {
            self.info.record_expr(object.span, ty);
            return ty;
        }
        if matches!(expected, Some(Type::Error)) {
            // Recovery context: the enclosing annotation already
            // failed, so the missing-context error would only cascade.
            self.info.record_expr(object.span, Type::Error);
            return Type::Error;
        }
        if !mode_error {
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                format!(
                    "`Result.{}` requires a concrete expected type \
                     `Result[T, E]`; annotate the binding or context, for \
                     example `let x: Result[int, string] = Result.{}`",
                    field.name, field.name
                ),
                span,
            );
        }
        self.info.record_expr(object.span, Type::Error);
        Type::Error
    }

    fn infer_struct_literal(
        &mut self,
        type_name: &Ident,
        fields: &[yom_ast::FieldInit],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        let Some(Type::Struct(struct_symbol)) = self.nominal_use(type_name) else {
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                format!("unknown struct `{}`", type_name.name),
                type_name.span,
            );
            for field in fields {
                let _ = self.infer_expr(&field.value, None);
            }
            return Type::Error;
        };
        let struct_symbol = if let Some(&decl) = self.struct_templates.get(&struct_symbol) {
            match expected {
                Some(Type::Struct(id))
                    if self.info.struct_by_symbol(id).and_then(|s| s.template)
                        == Some(struct_symbol) =>
                {
                    id
                }
                Some(Type::Error) => return Type::Error,
                _ => return self.infer_struct_instance(struct_symbol, decl, fields, span),
            }
        } else {
            struct_symbol
        };
        let struct_ty = Type::Struct(struct_symbol);
        let info = self.info.struct_by_symbol(struct_symbol).cloned();
        let mut seen = HashSet::new();
        for field in fields {
            if !seen.insert(field.name.name.clone()) {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!("duplicate field `{}` in struct literal", field.name.name),
                    field.name.span,
                );
            }
            let field_ty = info
                .as_ref()
                .and_then(|info| info.fields.iter().find(|f| f.name == field.name.name))
                .map(|f| f.ty);
            match field_ty {
                Some(ty) => {
                    let _ = self.infer_expr(&field.value, Some(ty));
                }
                None => {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "struct `{}` has no field `{}`",
                            type_name.name, field.name.name
                        ),
                        field.name.span,
                    );
                    let _ = self.infer_expr(&field.value, None);
                }
            }
        }
        if let Some(info) = &info {
            for field in &info.fields {
                if !seen.contains(&field.name) && !field.has_default {
                    self.error(
                        DiagnosticCode::STRUCT_ERROR,
                        format!(
                            "missing field `{}` in construction of `{}`",
                            field.name, type_name.name
                        ),
                        span,
                    );
                }
            }
        }
        struct_ty
    }

    fn infer_array_literal(
        &mut self,
        elements: &[Expr],
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        let expected_array = expected.and_then(|ty| match ty {
            Type::Array { element, length } => Some((element, length)),
            _ => None,
        });
        if elements.is_empty() {
            if let Some((element, length)) = expected_array
                && length == 0
            {
                return Type::Array { element, length };
            }
            if matches!(expected, Some(Type::Error)) {
                // Recovery context: the enclosing annotation already
                // failed; do not cascade a second diagnostic.
                return Type::Error;
            }
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                "cannot infer the element type of an empty array literal",
                span,
            );
            return Type::Error;
        }
        let mut inferred: Option<Type> = expected_array.map(|(element, _)| element.to_type());
        let mut resource_reported = false;
        for element in elements {
            let ty = if let Some(expected_ty) = inferred {
                self.infer_expr(element, Some(expected_ty))
            } else {
                // Propagate an `Error` recovery context so a nested
                // literal under an already-failed annotation does not
                // cascade a second storage diagnostic.
                let element_expected = if matches!(expected, Some(Type::Error)) {
                    Some(Type::Error)
                } else {
                    None
                };
                let ty = self.infer_expr(element, element_expected);
                if !ty.is_error() {
                    inferred = Some(ty);
                }
                ty
            };
            // ADR-021: a resource element is nested storage however
            // the array type was reached (inferred from a local or a
            // literal, nested, or in an argument). Diagnose once per
            // literal at the first such element; with an `Error`
            // expected type the annotation already reported it.
            if self.is_resource_ty(ty) {
                if !resource_reported && !matches!(expected, Some(Type::Error)) {
                    self.error_resource_storage(ty, element.span, "an array element");
                }
                resource_reported = true;
                inferred = Some(Type::Error);
                continue;
            }
            if let Some(current) = inferred
                && !ty.is_error()
                && !current.is_error()
                && current != ty
            {
                let current_display = self.display_type(current);
                let ty_display = self.display_type(ty);
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("array elements must have the same type, found `{current_display}` and `{ty_display}`"),
                    element.span,
                );
                inferred = Some(Type::Error);
            }
        }
        let element_ty = inferred.unwrap_or(Type::Error);
        let array_element = match element_ty {
            Type::Error => return Type::Error,
            Type::Primitive(primitive) if primitive != Primitive::Void => {
                ArrayElement::Primitive(primitive)
            }
            Type::Struct(symbol) => {
                if self.resource_symbols.contains(&symbol) {
                    // Backstop for the loop guard above (e.g. an
                    // expected element type reached without element
                    // inference reporting it).
                    if !resource_reported && !matches!(expected, Some(Type::Error)) {
                        self.error_resource_storage(element_ty, span, "an array element");
                    }
                    return Type::Error;
                }
                ArrayElement::Struct(symbol)
            }
            // Enum array elements stay deferred in P3.06 (ADR-012),
            // and the sealed owners are never array elements either
            // (ADR-029).
            Type::Enum(_)
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Child => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "array element type must be a primitive or struct type",
                    span,
                );
                return Type::Error;
            }
            _ => {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    "array element type must be a primitive or struct type",
                    span,
                );
                return Type::Error;
            }
        };
        if !self.validate_array_layout(array_element, elements.len(), span) {
            return Type::Error;
        }
        Type::Array {
            element: array_element,
            length: elements.len(),
        }
    }

    fn infer_array_repeat(
        &mut self,
        value: &Expr,
        count: usize,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        if count > MAX_ARRAY_LENGTH {
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                format!(
                    "array repeat count {count} exceeds the Phase 2 limit of {MAX_ARRAY_LENGTH} elements"
                ),
                span,
            );
            let _ = self.infer_expr(value, None);
            return Type::Error;
        }
        let expected_element = expected.and_then(|ty| match ty {
            Type::Array { element, .. } => Some(element.to_type()),
            _ => None,
        });
        let value_expected = expected_element.or(if matches!(expected, Some(Type::Error)) {
            Some(Type::Error)
        } else {
            None
        });
        let value_ty = self.infer_expr(value, value_expected);
        // ADR-021: repeating a resource is nested storage, diagnosed
        // as E2026 here — before the non-Copy repeat check below, so
        // it never surfaces as E2016. With an `Error` expected type
        // the enclosing annotation already reported the storage
        // (single diagnostic, no cascade).
        if self.is_resource_ty(value_ty) {
            if !matches!(expected, Some(Type::Error)) {
                self.error_resource_storage(value_ty, value.span, "an array element");
            }
            return Type::Error;
        }
        // Enum array elements stay deferred (ADR-012) and the sealed
        // owners are never array elements (ADR-029): reject with
        // `E2006` before the Copy-element check, so a non-Copy enum
        // or sealed repeat reports only the deferred-element error,
        // not `E2016` (B3).
        if matches!(
            value_ty,
            Type::Enum(_) | Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child
        ) {
            self.error(
                DiagnosticCode::UNKNOWN_TYPE,
                "array element type must be a primitive or struct type",
                value.span,
            );
            return Type::Error;
        }
        if !value_ty.is_error() && !self.info.is_copy_type(value_ty) {
            let display = self.display_type(value_ty);
            self.error(
                DiagnosticCode::IMPLICIT_COPY,
                format!("array repeat requires a Copy element type; `{display}` is non-Copy"),
                value.span,
            );
            return Type::Error;
        }
        let array_element = match value_ty {
            Type::Error => return Type::Error,
            Type::Primitive(primitive) if primitive != Primitive::Void => {
                ArrayElement::Primitive(primitive)
            }
            Type::Struct(symbol) => ArrayElement::Struct(symbol),
            // Enum array elements stay deferred in P3.06 (ADR-012),
            // and the sealed owners are never array elements either
            // (ADR-029).
            Type::Enum(_)
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Child => {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "array element type must be a primitive or struct type",
                    value.span,
                );
                return Type::Error;
            }
            _ => {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    "array element type must be a primitive or struct type",
                    value.span,
                );
                return Type::Error;
            }
        };
        if !self.validate_array_layout(array_element, count, span) {
            return Type::Error;
        }
        Type::Array {
            element: array_element,
            length: count,
        }
    }

    fn infer_int_literal(&mut self, value: u128, expected: Option<Type>, span: SourceSpan) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_integer() => expected,
            _ => Type::int(),
        };
        if let Some(primitive) = target.as_primitive()
            && !unsigned_literal_fits(primitive, value)
        {
            let target_display = self.display_type(target);
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                format!("integer literal {value} is out of range for `{target_display}`"),
                span,
            );
        }
        target
    }

    fn infer_float_literal(
        &mut self,
        value: f64,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_float() => expected,
            _ => Type::Primitive(Primitive::Float),
        };
        if target == Type::Primitive(Primitive::F32) && !(value as f32).is_finite() {
            self.error(
                DiagnosticCode::LITERAL_OUT_OF_RANGE,
                "float literal is out of range for `f32`",
                span,
            );
        }
        target
    }

    fn generic_self_template(&self, expr: &Expr) -> Option<SymbolId> {
        let symbol = self.current_self_struct?;
        (self.struct_templates.contains_key(&symbol) && self.is_self_receiver(expr))
            .then_some(symbol)
    }

    fn resolve_name_value(&mut self, ident: &Ident) -> Type {
        let Some(symbol_id) = self.resolution.symbol_at(ident.span) else {
            // Bare fallback `Option` (ADR-016): resolution deliberately
            // records nothing for the unshadowed name, so the checker
            // reports it here instead of a generic undefined name. Any
            // user declaration named `Option` resolves above.
            if self.is_option_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`Option` alone is not a concrete type or value; write \
                     `Option[T]` as a type or `Option.Some(...)` / \
                     `Option.None` as a value",
                    ident.span,
                );
            }
            if self.is_result_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`Result` alone is not a concrete type or value; write \
                     `Result[T, E]` as a type or `Result.Ok(...)` / \
                     `Result.Err(...)` as a value",
                    ident.span,
                );
            }
            if self.is_fallback_name(ident, "FloatConversionError") {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "construct a `FloatConversionError` variant instead of using the type as a value",
                    ident.span,
                );
            }
            if self.is_fallback_name(ident, "ConversionError") {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "construct `ConversionError.OutOfRange` instead of using the type as a value",
                    ident.span,
                );
            }
            if self.is_input_error_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`InputError` alone is not a value; construct a variant \
                     such as `InputError.Io` (the type `InputError` needs \
                     no import)",
                    ident.span,
                );
            }
            if self.is_json_error_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`JsonError` alone is not a value; construct a variant \
                     such as `JsonError.WrongKind` (the type `JsonError` needs \
                     no import)",
                    ident.span,
                );
            }
            if let Some(os) = self.os_fallback_enum_name(ident) {
                let example = match os {
                    OsEnum::Termination => "Termination.Exited(0)".to_owned(),
                    _ => format!("{}.{}", os.name(), os.variants()[0]),
                };
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` alone is not a value; construct a variant \
                         such as `{example}` (the type `{}` needs \
                         no import)",
                        os.name(),
                        os.name()
                    ),
                    ident.span,
                );
            }
            if let Some(sealed_ty) = self.sealed_fallback_type_name(ident) {
                // Bare sealed-owner name in value position (ADR-029):
                // a type name, never a value or a construction.
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` alone is not a value; it is a sealed \
                         compiler-provided type and cannot be constructed \
                         — obtain it from the compiler-provided operations",
                        sealed_ty.name()
                    ),
                    ident.span,
                );
            }
            if CollectionKind::from_name(&ident.name).is_some() {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` alone is not a value; construct it with `{}` and type arguments, for example `{}[...]()`",
                        ident.name,
                        ident.name,
                        ident.name
                    ),
                    ident.span,
                );
            }
            // Resolution should have reported other missing names; keep
            // the checker usable on partial resolution tables.
            return Type::Error;
        };
        let Some(kind) = self
            .resolution
            .symbols()
            .get(symbol_id)
            .map(|symbol| symbol.kind)
        else {
            return Type::Error;
        };
        if matches!(kind, SymbolKind::Local | SymbolKind::Parameter) {
            self.check_loop_root_read(symbol_id, ident.span);
        }
        match kind {
            SymbolKind::Local | SymbolKind::Parameter => self
                .local_types
                .get(&symbol_id)
                .copied()
                .or_else(|| self.info.symbol_type(symbol_id))
                .unwrap_or(Type::Error),
            SymbolKind::Result => {
                let ty = self.current_return;
                if self.info.symbol_type(symbol_id).is_none() {
                    self.info.record_symbol(symbol_id, ty);
                }
                ty
            }
            SymbolKind::Module => {
                // A module qualifier only qualifies exports (ADR-015);
                // using it as a value is `E2010`, never a silent capture.
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` is a module, not a value; call a public function as \
                         `{}.<function>(...)`",
                        ident.name, ident.name
                    ),
                    ident.span,
                );
                Type::Error
            }
            SymbolKind::Builtin
            | SymbolKind::Function
            | SymbolKind::Struct
            | SymbolKind::Enum
            | SymbolKind::Trait
            | SymbolKind::Method
            | SymbolKind::TraitMethod => {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` is not a value; call it with `(...)` where applicable",
                        ident.name
                    ),
                    ident.span,
                );
                Type::Error
            }
        }
    }

    fn infer_unary(
        &mut self,
        op: UnaryOp,
        operand: &Expr,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        match op {
            UnaryOp::Not => {
                let operand_ty = self.infer_expr(operand, Some(Type::bool()));
                if operand_ty.is_error() {
                    Type::Error
                } else {
                    Type::bool()
                }
            }
            UnaryOp::Neg => {
                if let ExprKind::IntLit(magnitude) = &operand.kind {
                    return self.infer_negative_int_literal(
                        *magnitude,
                        expected,
                        operand.span,
                        span,
                    );
                }
                let operand_expected = expected.filter(|ty| {
                    !ty.is_error()
                        && (ty
                            .as_primitive()
                            .is_some_and(|p| p.is_signed_integer() || p.is_float()))
                });
                let operand_ty = self.infer_expr(operand, operand_expected);
                if operand_ty.is_error() {
                    return Type::Error;
                }
                match operand_ty.as_primitive() {
                    Some(primitive) if primitive.is_signed_integer() || primitive.is_float() => {
                        operand_ty
                    }
                    Some(primitive) if primitive.is_unsigned_integer() => {
                        let operand_display = self.display_type(operand_ty);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("cannot apply unary `-` to unsigned type `{operand_display}`"),
                            span,
                        );
                        Type::Error
                    }
                    _ => {
                        let operand_display = self.display_type(operand_ty);
                        self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            format!("cannot apply unary `-` to `{operand_display}`"),
                            span,
                        );
                        Type::Error
                    }
                }
            }
        }
    }

    fn infer_negative_int_literal(
        &mut self,
        magnitude: u128,
        expected: Option<Type>,
        operand_span: SourceSpan,
        span: SourceSpan,
    ) -> Type {
        let target = match expected {
            Some(expected) if expected.is_error() => return Type::Error,
            Some(expected) if expected.is_integer() => expected,
            _ => Type::int(),
        };
        if let Some(primitive) = target.as_primitive() {
            if !negative_literal_fits(primitive, magnitude) {
                let target_display = self.display_type(target);
                self.error(
                    DiagnosticCode::LITERAL_OUT_OF_RANGE,
                    format!("integer literal -{magnitude} is out of range for `{target_display}`"),
                    span,
                );
            }
            // The inner literal is not independently range-checked: the
            // negated literal as a whole has been checked against the target.
            self.info.record_expr(operand_span, target);
        }
        target
    }

    fn infer_binary(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        expected: Option<Type>,
        span: SourceSpan,
    ) -> Type {
        match op {
            BinaryOp::And | BinaryOp::Or => {
                let left_ty = self.infer_expr(left, Some(Type::bool()));
                let right_ty = self.infer_expr(right, Some(Type::bool()));
                if left_ty.is_error() || right_ty.is_error() {
                    Type::Error
                } else {
                    Type::bool()
                }
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                let string_ty = Type::Primitive(Primitive::String);
                let allow_string = op == BinaryOp::Add;
                let forced =
                    expected.filter(|ty| ty.is_numeric() || (allow_string && *ty == string_ty));
                let (left_ty, right_ty) = self.infer_operand_pair(left, right, forced, |ty| {
                    ty.is_numeric() || (allow_string && ty == string_ty)
                });
                if left_ty.is_error() || right_ty.is_error() {
                    return Type::Error;
                }
                if left_ty != right_ty {
                    let left_display = self.display_type(left_ty);
                    let right_display = self.display_type(right_ty);
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "operator `{}` requires operands of the same type, found `{left_display}` and `{right_display}`",
                            binary_op_name(op)
                        ),
                        span,
                    );
                    return Type::Error;
                }
                if allow_string && left_ty == string_ty {
                    return string_ty;
                }
                if !left_ty.is_numeric() {
                    let left_display = self.display_type(left_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!(
                            "operator `{}` is not valid for `{left_display}`",
                            binary_op_name(op)
                        ),
                        span,
                    );
                    return Type::Error;
                }
                if op == BinaryOp::Rem && left_ty.is_float() {
                    let left_display = self.display_type(left_ty);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("operator `%` is only valid for integers, found `{left_display}`"),
                        span,
                    );
                    return Type::Error;
                }
                left_ty
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let (left_ty, right_ty) =
                    self.infer_operand_pair(left, right, None, is_equality_comparable);
                self.check_comparison_result(left_ty, right_ty, op, span, true)
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let (left_ty, right_ty) =
                    self.infer_operand_pair(left, right, None, |ty| ty.is_numeric());
                self.check_comparison_result(left_ty, right_ty, op, span, false)
            }
        }
    }

    fn check_comparison_result(
        &mut self,
        left_ty: Type,
        right_ty: Type,
        op: BinaryOp,
        span: SourceSpan,
        equality: bool,
    ) -> Type {
        if left_ty.is_error() || right_ty.is_error() {
            return Type::Error;
        }
        if left_ty != right_ty {
            let left_display = self.display_type(left_ty);
            let right_display = self.display_type(right_ty);
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!(
                    "operator `{}` requires operands of the same type, found `{left_display}` and `{right_display}`",
                    binary_op_name(op)
                ),
                span,
            );
            return Type::Error;
        }
        let valid = if equality {
            is_equality_comparable(left_ty)
        } else {
            left_ty.is_numeric() || left_ty == Type::Primitive(Primitive::String)
        };
        if !valid {
            let left_display = self.display_type(left_ty);
            self.error(
                DiagnosticCode::INVALID_OPERATION,
                format!(
                    "operator `{}` is not valid for `{left_display}`",
                    binary_op_name(op)
                ),
                span,
            );
            return Type::Error;
        }
        Type::bool()
    }

    fn infer_operand_pair(
        &mut self,
        left: &Expr,
        right: &Expr,
        forced: Option<Type>,
        compatible: impl Fn(Type) -> bool,
    ) -> (Type, Type) {
        if let Some(target) = forced {
            let left_ty = self.infer_expr(left, Some(target));
            let right_ty = self.infer_expr(right, Some(target));
            return (left_ty, right_ty);
        }
        let left_literal = is_untyped_numeric_literal(left);
        let right_literal = is_untyped_numeric_literal(right);
        if left_literal && !right_literal {
            let right_ty = self.infer_expr(right, None);
            let target = if compatible(right_ty) {
                Some(right_ty)
            } else {
                None
            };
            let left_ty = self.infer_expr(left, target);
            (left_ty, right_ty)
        } else {
            let left_ty = self.infer_expr(left, None);
            let target = if compatible(left_ty) {
                Some(left_ty)
            } else {
                None
            };
            let right_ty = self.infer_expr(right, target);
            (left_ty, right_ty)
        }
    }

    /// Ownership mode of a parameter symbol in the current function
    /// (receiver included). Symbols that are not parameters of the
    /// function being checked (for example the synthetic invariant
    /// `self`) default to read-only.
    fn param_mode_of(&self, symbol: SymbolId) -> ParamMode {
        self.current_param_modes
            .get(&symbol)
            .copied()
            .unwrap_or(ParamMode::Read)
    }

    /// Checks one explicit call argument against the mode its parameter
    /// declares (P3.01), then type-checks the argument expression.
    ///
    /// A missing, extra or wrong modifier is `E2010` (the argument does
    /// not match the callee signature) at the argument span. A correctly
    /// spelled `mut`/`move` argument must also name a plain binding:
    /// `mut` requires a mutable binding (`var` local, `mut` parameter or
    /// `mut self`), otherwise `E2004`; `move` requires an owned binding
    /// (any local, or a `take` parameter) and moving out of a borrowed
    /// parameter or a partial move is `E2001`. A correctly-spelled
    /// `move` of a whole scoped (`with`) owner is `E2026` (P3.12).
    fn check_call_argument(
        &mut self,
        arg: &Expr,
        expected_mode: ParamMode,
        expected: Option<Type>,
        param_name: &str,
        callee_name: &str,
    ) {
        let valid = self.check_argument_mode(arg, expected_mode, param_name, callee_name);
        let _ = self.infer_expr(arg, if valid { expected } else { None });
    }

    fn check_argument_mode(
        &mut self,
        arg: &Expr,
        expected_mode: ParamMode,
        param_name: &str,
        callee_name: &str,
    ) -> bool {
        let actual = argument_mode(arg);
        if actual != expected_mode {
            let message = match expected_mode {
                ParamMode::Read => format!(
                    "`{callee_name}` parameter `{param_name}` is an ordinary read parameter; remove the `{}` modifier",
                    argument_spelling(actual)
                ),
                ParamMode::Mut => format!(
                    "`{callee_name}` parameter `{param_name}` requires a `mut` argument; write `mut <binding>`"
                ),
                ParamMode::Take => format!(
                    "`{callee_name}` parameter `{param_name}` requires a `move` argument; write `move <binding>`"
                ),
                // Receivers are never explicit arguments.
                ParamMode::MutReceiver => format!(
                    "`{callee_name}` parameter `{param_name}` requires a `mut` argument; write `mut <binding>`"
                ),
            };
            self.error(DiagnosticCode::INVALID_CALL, message, arg.span);
        } else if actual != ParamMode::Read {
            self.check_argument_target(arg, actual);
            // A correctly-spelled `move` of a whole scoped (`with`)
            // owner would consume it out of its block (P3.12,
            // ADR-023): reject with `E2026` at the whole argument
            // (modifier included, like the target checks above).
            // This is the one shared consuming-argument site, so it
            // covers plain functions, methods and module calls, and
            // nested calls reach it through their own inference.
            // A mode mismatch above keeps its single `E2010`.
            if actual == ParamMode::Take
                && let Some((source, _)) = self.scoped_name(arg)
            {
                let action = format!("pass scoped resource `{source}` as a `move` argument");
                self.error_scoped_transfer(action, arg.span);
                return false;
            }
        }
        true
    }

    /// Validates the binding named by a correctly-spelled `mut`/`move`
    /// argument. Diagnostics are reported at the whole argument span
    /// (modifier included) so the caret covers the explicit mode.
    fn check_argument_target(&mut self, arg: &Expr, mode: ParamMode) {
        let operand = unwrap_argument(arg);
        if matches!(mode, ParamMode::Mut | ParamMode::Take) {
            let _ = self.check_expr_root_access(operand, true, arg.span);
        }
        let ExprKind::Name(ident) = &operand.kind else {
            // P3.01 supports only plain named bindings for explicit
            // arguments: no partial moves/borrows, no arbitrary
            // expressions, nothing executed as an ordinary read.
            if mode == ParamMode::Take {
                self.error(
                    DiagnosticCode::USE_AFTER_MOVE,
                    "a `move` argument must name a binding directly; partial moves are rejected",
                    arg.span,
                );
            } else {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "a `mut` argument must name a binding directly; write `mut <binding>`",
                    arg.span,
                );
            }
            return;
        };
        let Some(symbol_id) = self.resolution.symbol_at(ident.span) else {
            return;
        };
        let Some(info) = self.resolution.symbols().get(symbol_id).cloned() else {
            return;
        };
        match mode {
            ParamMode::Mut => {
                // ADR-009/B1: `mut self` permits checked changes to its
                // contents, never replacement of the receiver binding,
                // so forwarding it as an explicit replaceable `mut`
                // argument is rejected uniformly (call a mutating
                // method on `self` instead).
                if info.kind == SymbolKind::Parameter
                    && self.param_mode_of(symbol_id) == ParamMode::MutReceiver
                {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        "cannot forward `self` as a `mut` argument; `mut self` permits changing its contents but not replacing `self`; call a mutating method on it instead",
                        arg.span,
                    );
                    return;
                }
                let mutable_binding =
                    info.mutable && matches!(info.kind, SymbolKind::Local | SymbolKind::Parameter);
                if !mutable_binding {
                    self.error(
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        format!(
                            "cannot use `{}` as a `mut` argument; `mut` requires a `var` binding or a `mut` parameter",
                            ident.name
                        ),
                        arg.span,
                    );
                }
            }
            ParamMode::Take => {
                if let Some(binding) = self.loop_bindings.get(&symbol_id)
                    && !matches!(binding.access, LoopBindingAccess::Owned)
                {
                    self.error(
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot move borrowed loop element `{}`; clone it to produce an owned value",
                            ident.name
                        ),
                        arg.span,
                    );
                    return;
                }
                let owned = info.kind == SymbolKind::Local
                    || (info.kind == SymbolKind::Parameter
                        && self.param_mode_of(symbol_id) == ParamMode::Take);
                if !owned {
                    if info.kind == SymbolKind::Parameter {
                        self.error(
                            DiagnosticCode::USE_AFTER_MOVE,
                            format!("cannot move out of borrowed parameter `{}`", ident.name),
                            arg.span,
                        );
                    } else {
                        self.error(
                            DiagnosticCode::USE_AFTER_MOVE,
                            format!(
                                "cannot move `{}`; `move` requires an owned binding",
                                ident.name
                            ),
                            arg.span,
                        );
                    }
                }
            }
            ParamMode::Read | ParamMode::MutReceiver => {}
        }
    }

    fn infer_call(
        &mut self,
        callee: &Expr,
        type_args: Option<&[TypeExpr]>,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        match &callee.kind {
            ExprKind::Name(ident) => {
                self.infer_named_call(ident, callee, type_args, args, span, expected)
            }
            ExprKind::Member { object, field } => {
                self.info.record_expr(callee.span, Type::Error);
                if let Some(family) = self.conversion_family(callee) {
                    self.info.record_expr(object.span, Type::Error);
                    let Some(arg) =
                        self.conversion_argument(family, args, span, type_args.is_some())
                    else {
                        return Type::Error;
                    };
                    // Nested fixed expressions use ordinary inference. A
                    // symbolic template binding has no concrete type here;
                    // never defer its classification until specialization.
                    if let ExprKind::Name(name) = &arg.kind
                        && let Some(binding) = self.resolution.symbol_for(name.span)
                        && matches!(binding.kind, SymbolKind::Parameter | SymbolKind::Local)
                        && !self.local_types.contains_key(&binding.id)
                        && self.info.symbol_type(binding.id).is_none()
                    {
                        self.nonconcrete_conversion(family, arg.span);
                        return Type::Error;
                    }
                    let source = self.infer_expr(arg, None);
                    return self.select_conversion(family, source, arg.span, callee.span, span);
                }
                // `Enum.Variant(args...)` construction, not a method call.
                if let Some(enum_symbol) = self.enum_construction_symbol(object) {
                    return self.infer_user_variant(
                        enum_symbol,
                        object,
                        field,
                        args,
                        span,
                        expected,
                    );
                }
                // `Option.Some(...)` / `Option.None(...)` fallback
                // construction (ADR-016): the expected type, when one is
                // present, determines a `None` payload and checks a
                // `Some` payload exactly.
                if self.option_fallback_ident(object).is_some() {
                    return self.infer_option_construction(object, field, args, span, expected);
                }
                // `Result.Ok(...)` / `Result.Err(...)` fallback
                // construction (ADR-016, P3.09): both payload types
                // come from the expected `Result[T, E]` alone; unlike
                // `Option.Some`, the single argument can never infer
                // the specialization by itself.
                if self.result_fallback_ident(object).is_some() {
                    return self.infer_result_construction(object, field, args, span, expected);
                }
                // `InputError.Variant(...)` construction (ADR-020):
                // ordinary unit-enum construction against the one
                // synthesized enum, so arity is `E2010` and unknown
                // variants are `E2022` exactly as for a declared enum.
                if let Some(kind) = self.nominal_fallback(object) {
                    let enum_symbol = match self.intern_compiler_nominal(kind, object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, args, span, false);
                }
                // `JsonError.Variant(...)` construction (ADR-030):
                // ordinary construction against the one synthesized
                // enum, so payload arity is `E2010`, payload types
                // are `E2005` and unknown variants are `E2022`.
                if self.json_error_fallback_ident(object).is_some() {
                    let enum_symbol = match self.intern_json_error(object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, args, span, false);
                }
                // `FileError.Variant(...)` / `Termination.Exited(...)`
                // construction (ADR-029): ordinary construction
                // against the one synthesized enum, so payload arity
                // is `E2010`, payload types are `E2005` and unknown
                // variants are `E2022` exactly as for a declared enum.
                if let Some(os) = self.os_fallback_enum(object) {
                    let enum_symbol = match self.intern_os_enum(os, object.span) {
                        Type::Enum(symbol) => symbol,
                        _ => return Type::Error,
                    };
                    self.info.record_expr(object.span, Type::Enum(enum_symbol));
                    return self.infer_enum_construction(enum_symbol, field, args, span, false);
                }
                // `Arguments.member(...)` construction (ADR-029): the
                // sealed types have no members, methods or
                // constructors, so a call through the bare name is
                // `E2010` and forges nothing. A method call on a
                // sealed *value* is rejected by the generic
                // method-call path below instead.
                if let Some(sealed_ty) = self.sealed_fallback_type(object) {
                    self.info.record_expr(object.span, sealed_ty);
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!(
                            "`{}` is a sealed compiler-provided type and has no \
                             member `{}`; it cannot be constructed with member \
                             syntax — obtain it from the compiler-provided OS \
                             operations",
                            sealed_ty.name(),
                            field.name
                        ),
                        field.span,
                    );
                    for arg in args {
                        let _ = self.infer_expr(arg, None);
                    }
                    return Type::Error;
                }
                // `qualifier.export(args...)` on an imported module is an
                // ordinary direct call to the exported function, never a
                // method call with the module as a receiver (ADR-015).
                if let Some(return_type) = self.infer_module_call(object, field, args, span) {
                    return return_type;
                }
                let object_ty = self.infer_expr(object, None);
                if matches!(object_ty, Type::Struct(_))
                    && self.info.collection_of(object_ty).is_some()
                {
                    return self.infer_collection_method_call(object, object_ty, field, args, span);
                }
                let protocol_candidate = if matches!(object_ty, Type::Primitive(_)) {
                    self.protocol_primitive_method(object_ty, &field.name, span)
                } else {
                    None
                };
                match object_ty {
                    Type::Struct(_) | Type::Enum(_) | Type::Primitive(_)
                        if matches!(object_ty, Type::Struct(_))
                            || self.receiver_method(object_ty, &field.name).is_some()
                            || protocol_candidate.is_some() =>
                    {
                        let attach_failed = if let Type::Struct(id) = object_ty {
                            self.attach_impl_method(id, &field.name, span)
                        } else {
                            false
                        };
                        let mut candidates = self
                            .trait_method_candidates
                            .get(&(object_ty, field.name.clone()))
                            .cloned()
                            .unwrap_or_default();
                        if let Some(candidate) = protocol_candidate {
                            candidates.push(candidate);
                        }
                        let method = if !candidates.is_empty() {
                            let caller = span.file();
                            let visible = candidates
                                .into_iter()
                                .filter(|(trait_symbol, _)| {
                                    self.trait_visible_to(*trait_symbol, caller)
                                })
                                .collect::<Vec<_>>();
                            if visible.len() > 1 {
                                self.error(
                                    DiagnosticCode::AMBIGUOUS_METHOD,
                                    format!(
                                        "ambiguous call to method `{}` on `{}`; multiple trait implementations provide it",
                                        field.name,
                                        self.display_type(object_ty)
                                    ),
                                    span,
                                );
                                for arg in args {
                                    let _ = self.infer_expr(arg, None);
                                }
                                return Type::Error;
                            }
                            visible.first().map(|(_, method)| method.clone())
                        } else if self
                            .ambiguous_methods
                            .contains(&(object_ty, field.name.clone()))
                        {
                            self.error(
                                DiagnosticCode::AMBIGUOUS_METHOD,
                                format!(
                                    "ambiguous call to method `{}` on `{}`; multiple trait implementations provide it",
                                    field.name,
                                    self.display_type(object_ty)
                                ),
                                span,
                            );
                            for arg in args {
                                let _ = self.infer_expr(arg, None);
                            }
                            return Type::Error;
                        } else {
                            self.receiver_method(object_ty, &field.name).cloned()
                        };
                        let Some(method) = method else {
                            if !attach_failed {
                                self.error(
                                    DiagnosticCode::INVALID_CALL,
                                    format!("struct has no method `{}`", field.name),
                                    field.span,
                                );
                            }
                            for arg in args {
                                let _ = self.infer_expr(arg, None);
                            }
                            return Type::Error;
                        };
                        if self.resource_hook_symbols.contains(&method.symbol) {
                            // ADR-021: the destruction hook is invoked
                            // only by dropping the owner, never by an
                            // explicit source call — direct, recursive,
                            // or through a helper (all dispatch here by
                            // resolved identity). Ordinary structs may
                            // still define and call a `close` method.
                            let owner_display = self.display_type(object_ty);
                            self.error(
                                DiagnosticCode::INVALID_RESOURCE,
                                format!(
                                    "destruction hook `close` of resource \
                                     `{owner_display}` must not be called directly; \
                                     it runs automatically when the owner is dropped \
                                     — borrow the value to read it or move it to \
                                     transfer ownership"
                                ),
                                span,
                            );
                            for arg in args {
                                let _ = self.infer_expr(arg, None);
                            }
                            self.info.record_method_target(span, method.symbol);
                            return method.return_type;
                        }
                        if method.receiver == Some(yom_ast::ReceiverMode::Mut) {
                            let _ = self.check_expr_root_access(object, true, span);
                            let protected = self.report_protected_mutation(object);
                            if !protected && !self.is_mutable_lvalue(object) {
                                self.error(
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot call mutating method `{}` on an immutable receiver",
                                        field.name
                                    ),
                                    span,
                                );
                            }
                        }
                        if args.len() != method.params.len() {
                            self.error(
                                DiagnosticCode::INVALID_CALL,
                                format!(
                                    "method `{}` expects {} argument(s), found {}",
                                    field.name,
                                    method.params.len(),
                                    args.len()
                                ),
                                span,
                            );
                        }
                        for (index, arg) in args.iter().enumerate() {
                            // Arguments past the signature are covered
                            // by the arity `E2010` above alone; checking
                            // their modes too would duplicate it.
                            let Some(expected) = method.params.get(index).copied() else {
                                let _ = self.infer_expr(arg, None);
                                continue;
                            };
                            let mode = method
                                .param_modes
                                .get(index)
                                .copied()
                                .unwrap_or(ParamMode::Read);
                            let param_name = method
                                .param_names
                                .get(index)
                                .map(String::as_str)
                                .unwrap_or("argument");
                            self.check_call_argument(
                                arg,
                                mode,
                                Some(expected),
                                param_name,
                                &field.name,
                            );
                        }
                        self.info.record_method_target(span, method.symbol);
                        method.return_type
                    }
                    Type::Error => {
                        for arg in args {
                            let _ = self.infer_expr(arg, None);
                        }
                        Type::Error
                    }
                    other => {
                        let other_display = self.display_type(other);
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            format!(
                                "method call `.{}` is not supported for `{other_display}`",
                                field.name
                            ),
                            span,
                        );
                        for arg in args {
                            let _ = self.infer_expr(arg, None);
                        }
                        Type::Error
                    }
                }
            }
            _ => {
                let _ = self.infer_expr(callee, None);
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "expression is not callable; call a named function, builtin, or method",
                    callee.span,
                );
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Error
            }
        }
    }

    fn infer_named_call(
        &mut self,
        ident: &Ident,
        callee: &Expr,
        type_args: Option<&[TypeExpr]>,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        self.info.record_expr(callee.span, Type::Error);
        if self.resolution.symbol_at(ident.span).is_none()
            && let Some(kind) = CollectionKind::from_name(&ident.name)
        {
            return self
                .infer_collection_constructor(kind, callee, type_args, args, span, expected);
        }
        if let Some(symbol) = self.resolution.symbol_at(ident.span)
            && let Some(signature) = self.generics.get(&symbol).cloned()
        {
            return self.infer_generic(&signature, type_args, args, span, expected);
        }
        if type_args.is_some() {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                format!("`{}` is not generic; remove the type arguments", ident.name),
                callee.span,
            );
            return Type::Error;
        }
        let Some(symbol_id) = self.resolution.symbol_at(ident.span) else {
            // Bare fallback `Option(...)` call: resolution records no
            // symbol for the unshadowed name (ADR-016), so diagnose the
            // missing specialization here rather than silently.
            if self.is_option_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`Option` alone is not callable or a concrete type; write \
                     `Option[T]` as a type or `Option.Some(...)` / \
                     `Option.None` as a value",
                    ident.span,
                );
            }
            if self.is_result_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`Result` alone is not callable or a concrete type; write \
                     `Result[T, E]` as a type or `Result.Ok(...)` / \
                     `Result.Err(...)` as a value",
                    ident.span,
                );
            }
            if self.is_fallback_name(ident, "FloatConversionError") {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`FloatConversionError` alone is not callable",
                    ident.span,
                );
            }
            if self.is_fallback_name(ident, "ConversionError") {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`ConversionError` alone is not callable",
                    ident.span,
                );
            }
            if self.is_input_error_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`InputError` alone is not callable; construct a variant \
                     such as `InputError.Io`",
                    ident.span,
                );
            }
            if self.is_json_error_fallback_name(ident) {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "`JsonError` alone is not callable; construct a variant \
                     such as `JsonError.WrongKind`",
                    ident.span,
                );
            }
            if let Some(os) = self.os_fallback_enum_name(ident) {
                let example = match os {
                    OsEnum::Termination => "Termination.Exited(0)".to_owned(),
                    _ => format!("{}.{}", os.name(), os.variants()[0]),
                };
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` alone is not callable; construct a variant \
                         such as `{example}`",
                        os.name()
                    ),
                    ident.span,
                );
            }
            if let Some(sealed_ty) = self.sealed_fallback_type_name(ident) {
                // `Arguments(...)` / `ProcessOutput(...)` (ADR-029):
                // the sealed types are not callable constructors, so
                // no integer, buffer or other argument can forge one.
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{}` alone is not callable; it is a sealed \
                         compiler-provided type and cannot be constructed \
                         — obtain it from the compiler-provided operations",
                        sealed_ty.name()
                    ),
                    ident.span,
                );
            }
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Type::Error;
        };
        let Some((kind, name)) = self
            .resolution
            .symbols()
            .get(symbol_id)
            .map(|symbol| (symbol.kind, symbol.name.clone()))
        else {
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Type::Error;
        };
        match kind {
            SymbolKind::Builtin => self.infer_builtin_call(&name, args, span),
            SymbolKind::Function => {
                let signature = self.signatures.get(&symbol_id).cloned();
                match signature {
                    Some(signature) => {
                        if args.len() != signature.params.len() {
                            self.error(
                                DiagnosticCode::INVALID_CALL,
                                format!(
                                    "function `{name}` expects {} argument(s), found {}",
                                    signature.params.len(),
                                    args.len()
                                ),
                                span,
                            );
                        }
                        for (index, arg) in args.iter().enumerate() {
                            // Extra arguments are covered by the arity
                            // `E2010` alone (no duplicate mode `E2010`).
                            let Some(expected) = signature.params.get(index).copied() else {
                                let _ = self.infer_expr(arg, None);
                                continue;
                            };
                            let mode = signature
                                .param_modes
                                .get(index)
                                .copied()
                                .unwrap_or(ParamMode::Read);
                            let param_name = signature
                                .param_names
                                .get(index)
                                .map(String::as_str)
                                .unwrap_or("argument");
                            self.check_call_argument(arg, mode, Some(expected), param_name, &name);
                        }
                        signature.return_type
                    }
                    None => {
                        for arg in args {
                            let _ = self.infer_expr(arg, None);
                        }
                        Type::Error
                    }
                }
            }
            SymbolKind::Local
            | SymbolKind::Parameter
            | SymbolKind::Result
            | SymbolKind::Struct
            | SymbolKind::Enum
            | SymbolKind::Trait
            | SymbolKind::Method
            | SymbolKind::TraitMethod
            | SymbolKind::Module => {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!("`{name}` is not callable"),
                    callee.span,
                );
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Error
            }
        }
    }

    /// Checks one trusted call (the six `__env_*` operations, the
    /// two `__fs_*` operations, and the eight `__json_*` operations)
    /// against its [`EnvOp`] descriptor (ADR-029/ADR-030): the canonical
    /// signature is materialized with this checker's interners and
    /// projected into the ordinary function-call argument path, so
    /// arity (`E2010`), explicit modes (`E2010` for a plain read
    /// where `mut`/`move` is required or a modifier on a read
    /// parameter, `E2004` for a `mut` argument that does not name a
    /// mutable binding, `E2001`/`E2026` for an invalid `move`
    /// target) and argument types (`E2005`, including a substituted
    /// sealed owner) are exactly the diagnostics an ordinary wrapper
    /// call with the same signature would report. Like every call,
    /// the result stays impure in contract predicates.
    fn infer_env_call(&mut self, op: EnvOp, args: &[Expr], span: SourceSpan) -> Type {
        let signature = op.signature(span);
        if args.len() != signature.params.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "function `{}` expects {} argument(s), found {}",
                    op.trusted().name(),
                    signature.params.len(),
                    args.len()
                ),
                span,
            );
        }
        let mut params = Vec::with_capacity(signature.params.len());
        for param in &signature.params {
            params.push(self.materialize_canonical(param, span));
        }
        let return_type = self.materialize_canonical(&signature.return_type, span);
        for (index, arg) in args.iter().enumerate() {
            // Extra arguments are covered by the arity `E2010` alone
            // (no duplicate mode `E2010`), exactly as for functions.
            let Some(expected) = params.get(index).copied() else {
                let _ = self.infer_expr(arg, None);
                continue;
            };
            let mode = op.modes()[index];
            let param_name = signature.param_names[index].as_str();
            self.check_call_argument(arg, mode, Some(expected), param_name, op.trusted().name());
        }
        return_type
    }

    fn infer_builtin_call(&mut self, name: &str, args: &[Expr], span: SourceSpan) -> Type {
        // Trusted OS operations (ADR-029) are the one builtin
        // family with non-read parameters: they are checked through
        // their descriptor signature on the ordinary function-call
        // path below, never through the plain-read rule here. This
        // dispatch is reached only for a resolved builtin symbol, so
        // a user declaration of the same spelling keeps its ordinary
        // function meaning and never arrives here.
        if let Some(op) = env_op_from_name(name) {
            return self.infer_env_call(op, args, span);
        }
        // Builtins borrow their arguments read-only (except `buffer_push`,
        // which is checked separately below); explicit `mut`/`move`
        // argument modifiers are never accepted here (P3.01). Only
        // arguments within the builtin's arity are mode-checked, so an
        // extra modified argument reports the arity `E2010` alone.
        let expected_arity = match name {
            "__write_stdout" | "__write_stderr" => 1,
            "__decode_utf8" | "__encode_utf8" => 1,
            "print" | "clone" | "buffer_len" | "string_len" | "len" | "to_string"
            | "discard_result" => 1,
            "buffer_push" | "buffer_get" | "__byte_at" => 2,
            "__slice" => 3,
            _ => 0,
        };
        for arg in args.iter().take(expected_arity) {
            let mode = argument_mode(arg);
            if mode != ParamMode::Read {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{name}` does not accept a `{}` argument; builtin arguments are plain reads",
                        argument_spelling(mode)
                    ),
                    arg.span,
                );
            }
        }
        let check_arity = |this: &mut Self, expected: usize| {
            if args.len() != expected {
                this.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "`{name}` expects {expected} argument(s), found {}",
                        args.len()
                    ),
                    span,
                );
            }
        };
        match name {
            "print" => {
                check_arity(self, 1);
                for arg in args {
                    let arg_ty = self.infer_expr(arg, None);
                    if !arg_ty.is_error()
                        && !arg_ty.is_printable()
                        && !self.record_display_builtin(arg_ty, span, arg.span)
                    {
                        let arg_display = self.display_type(arg_ty);
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            format!("`print` cannot print a value of type `{arg_display}`"),
                            arg.span,
                        );
                    }
                }
                Type::void()
            }
            "clone" => {
                check_arity(self, 1);
                let Some(arg) = args.first() else {
                    return Type::Error;
                };
                let arg_ty = self.infer_expr(arg, None);
                if self.is_resource_ty(arg_ty) {
                    // ADR-021: a resource is move-only even with only
                    // scalar fields; builtin `clone` would duplicate
                    // the owner identity. A user-defined `clone`
                    // shadows this builtin and stays an ordinary call.
                    let arg_display = self.display_type(arg_ty);
                    self.error(
                        DiagnosticCode::INVALID_RESOURCE,
                        format!(
                            "cannot clone resource `{arg_display}`; borrow the \
                             value to read it or move it to transfer ownership \
                             (never clone a resource)"
                        ),
                        span,
                    );
                    Type::Error
                } else if self.type_contains_child(arg_ty) {
                    // ADR-031: `Child` is movable but never
                    // cloneable, including transitively inside
                    // aggregates; cloning would duplicate the
                    // single child owner.
                    let arg_display = self.display_type(arg_ty);
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "cannot clone a value of type `{arg_display}`; \
                             `Child` is never cloneable, even inside \
                             aggregates — move the value to transfer ownership"
                        ),
                        span,
                    );
                    Type::Error
                } else if arg_ty.is_void() {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        "cannot clone a value of type `void`",
                        arg.span,
                    );
                    Type::Error
                } else if arg_ty.is_error() {
                    Type::Error
                } else {
                    arg_ty
                }
            }
            "buffer_new" => {
                check_arity(self, 0);
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Primitive(Primitive::Buffer)
            }
            "buffer_push" => {
                check_arity(self, 2);
                let mut buffer_ty = Type::Error;
                if let Some(arg) = args.first() {
                    buffer_ty = self.infer_expr(arg, Some(Type::Primitive(Primitive::Buffer)));
                }
                if let Some(arg) = args.get(1) {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::U8)));
                }
                for arg in args.iter().skip(2) {
                    let _ = self.infer_expr(arg, None);
                }
                if args.len() == 2
                    && buffer_ty == Type::Primitive(Primitive::Buffer)
                    && let Some(arg) = args.first()
                {
                    // Protected traversal keeps E2018 precedence (P2.22);
                    // the read-only borrow check applies only when no
                    // protected step was reported for this same path.
                    let protected = self.report_protected_mutation(arg);
                    if !protected && let Some(root) = self.read_only_borrowed_root_name(arg) {
                        self.error(
                            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                            format!("cannot mutate a buffer through read-only binding `{root}`"),
                            arg.span,
                        );
                    }
                }
                Type::void()
            }
            "buffer_get" => {
                check_arity(self, 2);
                if let Some(arg) = args.first() {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::Buffer)));
                }
                if let Some(arg) = args.get(1) {
                    let _ = self.infer_expr(arg, Some(Type::int()));
                }
                for arg in args.iter().skip(2) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Primitive(Primitive::U8)
            }
            "__decode_utf8" | "__encode_utf8" => {
                check_arity(self, 1);
                let (input, output) = if name == "__decode_utf8" {
                    (Primitive::Buffer, Primitive::String)
                } else {
                    (Primitive::String, Primitive::Buffer)
                };
                for (i, arg) in args.iter().enumerate() {
                    let _ = self.infer_expr(arg, (i == 0).then_some(Type::Primitive(input)));
                }
                Type::Primitive(output)
            }
            "buffer_len" => {
                check_arity(self, 1);
                if let Some(arg) = args.first() {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::Buffer)));
                }
                for arg in args.iter().skip(1) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            "string_len" | "__write_stdout" | "__write_stderr" => {
                check_arity(self, 1);
                if let Some(arg) = args.first() {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::String)));
                }
                for arg in args.iter().skip(1) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            "len" => {
                check_arity(self, 1);
                if let Some(arg) = args.first() {
                    // The argument is an ordinary read evaluated once;
                    // only its fixed array type matters here, and the
                    // element count comes from that type (ADR-011).
                    let arg_ty = self.infer_expr(arg, None);
                    if !arg_ty.is_error() && !matches!(arg_ty, Type::Array { .. }) {
                        let arg_display = self.display_type(arg_ty);
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            format!("`len` expects a fixed-size array, found `{arg_display}`"),
                            arg.span,
                        );
                    }
                }
                for arg in args.iter().skip(1) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            "to_string" => {
                check_arity(self, 1);
                if let Some(arg) = args.first() {
                    let arg_ty = self.infer_expr(arg, None);
                    if !arg_ty.is_error() && !self.record_display_builtin(arg_ty, span, arg.span) {
                        let arg_display = self.display_type(arg_ty);
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            format!("`to_string` expects a `Display` value, found `{arg_display}`"),
                            arg.span,
                        );
                    }
                }
                for arg in args.iter().skip(1) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Primitive(Primitive::String)
            }
            "discard_result" => {
                // Explicit opt-out for an intentional discard (ADR-019,
                // P3.30): one plain direct `Result[T, E]` argument
                // (including `void` success), evaluated once as a read.
                // Arity/mode failures are `E2010` above; every other
                // type (including `Option` and lookalike enums found by
                // the compiler-specialization check) is `E2005`. The
                // result is `void`, so binding it or propagating it
                // with `?` is the ordinary `E2005` void misuse. No
                // constructor context is inferred for the argument.
                check_arity(self, 1);
                let Some(arg) = args.first() else {
                    return Type::Error;
                };
                let arg_ty = self.infer_expr(arg, None);
                if !arg_ty.is_error() && self.result_spec_pair(arg_ty).is_none() {
                    let arg_display = self.display_type(arg_ty);
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "`discard_result` expects a `Result[T, E]` value, found `{arg_display}`"
                        ),
                        arg.span,
                    );
                }
                for arg in args.iter().skip(1) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::void()
            }
            // Trusted private operations (ADR-020): resolved by
            // identity only inside their own bundled modules (the
            // resolver capability), dispatched here by the builtin
            // symbol's name. Arity/mode failures are `E2010` above
            // and argument type failures `E2005` through the ordinary
            // expected-type path; like every call they stay impure in
            // predicates (`E2013`/`E2020`/`E2019`).
            "__monotonic_ns" | "__unix_ns" => {
                check_arity(self, 0);
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            "__read_line" => {
                check_arity(self, 0);
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                let success_ty = Type::Primitive(Primitive::String);
                let error_ty = self.intern_compiler_nominal(CompilerNominal::InputError, span);
                self.intern_result(success_ty, error_ty, span)
            }
            "__byte_at" => {
                check_arity(self, 2);
                if let Some(arg) = args.first() {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::String)));
                }
                if let Some(arg) = args.get(1) {
                    let _ = self.infer_expr(arg, Some(Type::int()));
                }
                for arg in args.iter().skip(2) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            // Trusted private operation (ADR-027, P3.40): checked
            // UTF-8 byte-range slice returning freshly owned text;
            // range and scalar-boundary failures trap at runtime in
            // both backends like an out-of-bounds index.
            "__slice" => {
                check_arity(self, 3);
                if let Some(arg) = args.first() {
                    let _ = self.infer_expr(arg, Some(Type::Primitive(Primitive::String)));
                }
                if let Some(arg) = args.get(1) {
                    let _ = self.infer_expr(arg, Some(Type::int()));
                }
                if let Some(arg) = args.get(2) {
                    let _ = self.infer_expr(arg, Some(Type::int()));
                }
                for arg in args.iter().skip(3) {
                    let _ = self.infer_expr(arg, None);
                }
                Type::Primitive(Primitive::String)
            }
            "alloc_count" | "free_count" | "live_allocations" => {
                check_arity(self, 0);
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                Type::int()
            }
            _ => {
                for arg in args {
                    let _ = self.infer_expr(arg, None);
                }
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!("unknown builtin `{name}`"),
                    span,
                );
                Type::Error
            }
        }
    }
}

/// Validate metadata against the interner, never infer identity from it.
fn canonical_enum(symbol: SymbolId, types: &TypeInfo) -> Option<CanonicalType> {
    let &(kind, index) = types.builtin_enums.get(&symbol)?;
    let info = types.enums.get(index)?;
    if info.symbol != symbol || info.template.is_some() {
        return None;
    }
    let variants = &info.variants;
    let matches = |tag: usize, name: &str, payload: &[Type]| {
        variants.get(tag).is_some_and(|actual| {
            let fields = actual.payload.iter().map(|field| field.ty);
            actual.name == name
                && actual.discriminant as usize == tag
                && fields.eq(payload.iter().copied())
        })
    };
    let valid = |names: &[&str], payload: &dyn Fn(usize) -> Vec<Type>| {
        variants.len() == names.len()
            && names
                .iter()
                .enumerate()
                .all(|(i, name)| matches(i, name, &payload(i)))
    };
    match kind {
        BuiltinEnum::Option(payload) => {
            let shape = matches(0, "None", &[]) && matches(1, "Some", &[payload]);
            if variants.len() != 2 || !shape {
                return None;
            }
            let inner = types.canonical_type_of(payload)?;
            Some(CanonicalType::Option(Box::new(inner)))
        }
        BuiltinEnum::Result(ok, err) => {
            let success = (!ok.is_void()).then_some(ok);
            let shape = matches(0, "Ok", success.as_slice()) && matches(1, "Err", &[err]);
            if variants.len() != 2 || !shape {
                return None;
            }
            Some(CanonicalType::Result(
                Box::new(types.canonical_type_of(ok)?),
                Box::new(types.canonical_type_of(err)?),
            ))
        }
        BuiltinEnum::Nominal(kind) => {
            valid(kind.variants(), &|_| Vec::new()).then_some(CanonicalType::Nominal(kind))
        }
        BuiltinEnum::JsonError => {
            let shape = valid(&JSON_ERROR_VARIANTS, &json_error_variant_payload);
            shape.then_some(CanonicalType::JsonError)
        }
        BuiltinEnum::Os(os) => {
            let shape = valid(os.variants(), &|i| os_variant_payload(os, i));
            shape.then_some(CanonicalType::Os(os))
        }
    }
}

fn canonical_type_of(ty: Type, types: &TypeInfo) -> Option<CanonicalType> {
    match ty {
        Type::Primitive(primitive) => Some(CanonicalType::Primitive(primitive)),
        Type::Arguments => Some(CanonicalType::Arguments),
        Type::ProcessOutput => Some(CanonicalType::ProcessOutput),
        Type::JsonValue => Some(CanonicalType::JsonValue),
        Type::Child => Some(CanonicalType::Child),
        Type::Array { element, length } => match element {
            ArrayElement::Primitive(primitive) => Some(CanonicalType::Array(
                Box::new(CanonicalType::Primitive(primitive)),
                length,
            )),
            ArrayElement::Struct(_) => None,
        },
        Type::Enum(symbol) => canonical_enum(symbol, types),
        Type::Struct(_) | Type::Error => None,
    }
}

/// The `InputError` variant names in tag order (ADR-020, P3.23).
pub const INPUT_ERROR_VARIANTS: [&str; 6] = [
    "EndOfInput",
    "Io",
    "InvalidText",
    "LineTooLong",
    "InvalidInteger",
    "Overflow",
];

/// Spelling of a mode at a call argument (`mut` / `move`), as opposed
/// to its declaration spelling (`mut` / `take`) — diagnostics about a
/// written argument must say `move`, never `take` (review R3.2).
fn argument_spelling(mode: ParamMode) -> &'static str {
    match mode {
        ParamMode::Mut | ParamMode::MutReceiver => "mut",
        ParamMode::Take => "move",
        ParamMode::Read => "",
    }
}

/// Explicit mode written on a call argument (`mut x` / `move x`), or
/// `Read` for a plain argument expression.
fn argument_mode(expr: &Expr) -> ParamMode {
    match &expr.kind {
        ExprKind::MutArg(_) => ParamMode::Mut,
        ExprKind::MoveArg(_) => ParamMode::Take,
        _ => ParamMode::Read,
    }
}

/// Returns whether a type annotation is exactly the bare spelling
/// `void` (no array wrapper, no type application). Used by the
/// `Option`/`Result` application checks, which diagnose a `void`
/// payload themselves instead of cascading the ordinary
/// "`void` is only valid as a function return type" error.
fn is_bare_void_type(ty: &yom_ast::TypeExpr) -> bool {
    ty.array.is_none() && ty.type_args.is_none() && ty.name.name == "void"
}

/// Types whose value is a live handle for borrow-overlap purposes.
fn is_handle_type(ty: Type) -> bool {
    matches!(
        ty,
        Type::Struct(_)
            | Type::Enum(_)
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Child
            | Type::Array { .. }
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

/// The operand expression under an explicit `mut`/`move` argument
/// wrapper, or the expression itself for a plain argument.
fn unwrap_argument(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => inner,
        _ => expr,
    }
}

fn is_old_capture_scalar(ty: Type) -> bool {
    matches!(
        ty,
        Type::Primitive(primitive)
            if primitive == Primitive::Bool || primitive.is_numeric()
    )
}

fn is_equality_comparable(ty: Type) -> bool {
    matches!(
        ty,
        Type::Primitive(primitive)
            if primitive != Primitive::Void && primitive != Primitive::Buffer
    )
}

/// Computes the physical enum layout (ADR-012) from per-variant payload
/// types: a 4-byte tag at offset 0, then an aligned payload union whose
/// fields use the shared physical slot rules starting at
/// `payload_offset = align_up(4, max(1, maximum payload alignment))`.
/// Returns the total layout, the payload offset, and per-variant absolute
/// field offsets. Checked arithmetic; oversized results are layout
/// errors, never wrapped sizes.
fn enum_layout_from_payloads(
    payloads: &[Vec<Type>],
) -> Result<(Layout, usize, Vec<Vec<usize>>), LayoutCheckError> {
    let slot_of = |ty: Type| -> Layout {
        // `Error` payloads (already diagnosed as unknown types) fall
        // back to a handle slot so layout stays total for recovery.
        slot_layout(ty).unwrap_or(HANDLE_LAYOUT)
    };
    let mut max_align = 1usize;
    for variant in payloads {
        for field_ty in variant {
            max_align = max_align.max(slot_of(*field_ty).align);
        }
    }
    let payload_offset = checked_align_up(4, max_align).map_err(|_| {
        LayoutCheckError::Layout("enum payload offset overflows the target".to_owned())
    })?;
    let mut all_offsets = Vec::with_capacity(payloads.len());
    let mut payload_size = 0usize;
    for variant in payloads {
        let mut cursor = payload_offset;
        let mut offsets = Vec::with_capacity(variant.len());
        for field_ty in variant {
            let layout = slot_of(*field_ty);
            let aligned = checked_align_up(cursor, layout.align.max(1)).map_err(|_| {
                LayoutCheckError::Layout("enum payload offset overflows the target".to_owned())
            })?;
            offsets.push(aligned);
            cursor = aligned.checked_add(layout.size).ok_or_else(|| {
                LayoutCheckError::Layout("enum payload size overflows the target".to_owned())
            })?;
        }
        payload_size = payload_size.max(cursor - payload_offset);
        all_offsets.push(offsets);
    }
    let align = max_align.max(4);
    let end = payload_offset
        .checked_add(payload_size)
        .ok_or_else(|| LayoutCheckError::Layout("enum size overflows the target".to_owned()))?;
    let size = checked_align_up(end, align)
        .map_err(|_| LayoutCheckError::Layout("enum size overflows the target".to_owned()))?;
    if size > MAX_AGGREGATE_BYTES {
        return Err(LayoutCheckError::Layout(format!(
            "enum size {size} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes"
        )));
    }
    Ok((Layout { size, align }, payload_offset, all_offsets))
}

/// Physical layout of a compiler-provided enum without interning metadata.
fn compiler_enum_layout(name: &str) -> Option<Result<Layout, String>> {
    let payloads: Vec<Vec<Type>> = if let Some(kind) = CompilerNominal::lookup(name) {
        vec![Vec::new(); kind.variants().len()]
    } else if name == "JsonError" {
        (0..JSON_ERROR_VARIANTS.len())
            .map(json_error_variant_payload)
            .collect()
    } else {
        let os = os_enum_from_name(name)?;
        (0..os.variants().len())
            .map(|tag| os_variant_payload(os, tag))
            .collect()
    };
    Some(match enum_layout_from_payloads(&payloads) {
        Ok((layout, _, _)) => Ok(layout),
        Err(LayoutCheckError::Layout(message)) => Err(message),
        Err(LayoutCheckError::Cycle { name }) => {
            Err(format!("enum layout cycle involving `{name}`"))
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn type_layout_and_copy(
    ty: Type,
    field_types: &HashMap<SymbolId, Vec<Type>>,
    enum_payloads: &HashMap<SymbolId, Vec<Vec<Type>>>,
    nominal_names: &HashMap<SymbolId, String>,
    resources: &HashSet<SymbolId>,
    collections: &HashSet<SymbolId>,
    visiting: &mut Vec<SymbolId>,
    cache: &mut HashMap<SymbolId, (Layout, bool)>,
) -> Result<(Layout, bool), LayoutCheckError> {
    match ty {
        Type::Primitive(Primitive::Void) => Err(LayoutCheckError::Layout(
            "`void` is not a valid field or array element type".to_owned(),
        )),
        Type::Primitive(Primitive::String | Primitive::Buffer)
        | Type::Arguments
        | Type::ProcessOutput
        | Type::JsonValue
        | Type::Child => Ok((Layout { size: 8, align: 8 }, false)),
        Type::Primitive(primitive) => Ok((primitive.layout(), true)),
        Type::Struct(symbol) => {
            if collections.contains(&symbol) {
                return Ok((HANDLE_LAYOUT, false));
            }
            if let Some(found) = cache.get(&symbol) {
                return Ok(*found);
            }
            if let Some(position) = visiting.iter().position(|entry| *entry == symbol) {
                let cycle_name = nominal_names
                    .get(&visiting[position])
                    .cloned()
                    .unwrap_or_else(|| format!("struct#{symbol}"));
                return Err(LayoutCheckError::Cycle { name: cycle_name });
            }
            visiting.push(symbol);
            let types = field_types.get(&symbol).cloned().unwrap_or_default();
            let mut offset = 0usize;
            let mut align = 1usize;
            // ADR-021: a resource is never Copy, whatever its fields.
            let mut copyable = !resources.contains(&symbol);
            for field_ty in types {
                let (field_layout, field_copy) = type_layout_and_copy(
                    field_ty,
                    field_types,
                    enum_payloads,
                    nominal_names,
                    resources,
                    collections,
                    visiting,
                    cache,
                )?;
                let aligned =
                    checked_align_up(offset, field_layout.align.max(1)).map_err(|_| {
                        LayoutCheckError::Layout("struct field offset overflows".to_owned())
                    })?;
                offset = aligned.checked_add(field_layout.size).ok_or_else(|| {
                    LayoutCheckError::Layout("struct size overflows the target".to_owned())
                })?;
                align = align.max(field_layout.align.max(1));
                copyable = copyable && field_copy;
            }
            visiting.pop();
            let size = checked_align_up(offset, align).map_err(|_| {
                LayoutCheckError::Layout("struct size overflows the target".to_owned())
            })?;
            if size > MAX_AGGREGATE_BYTES {
                return Err(LayoutCheckError::Layout(format!(
                    "struct size {size} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes"
                )));
            }
            let layout = Layout { size, align };
            cache.insert(symbol, (layout, copyable));
            Ok((layout, copyable))
        }
        Type::Enum(symbol) => {
            if let Some(found) = cache.get(&symbol) {
                return Ok(*found);
            }
            if let Some(position) = visiting.iter().position(|entry| *entry == symbol) {
                let cycle_name = nominal_names
                    .get(&visiting[position])
                    .cloned()
                    .unwrap_or_else(|| format!("enum#{symbol}"));
                return Err(LayoutCheckError::Cycle { name: cycle_name });
            }
            let payloads = enum_payloads.get(&symbol).cloned().unwrap_or_default();
            let (layout, _, _) = enum_layout_from_payloads(&payloads)?;
            visiting.push(symbol);
            let mut copyable = true;
            for variant in &payloads {
                for field_ty in variant {
                    let (_, field_copy) = type_layout_and_copy(
                        *field_ty,
                        field_types,
                        enum_payloads,
                        nominal_names,
                        resources,
                        collections,
                        visiting,
                        cache,
                    )?;
                    copyable = copyable && field_copy;
                }
            }
            visiting.pop();
            cache.insert(symbol, (layout, copyable));
            Ok((layout, copyable))
        }
        Type::Array { element, length } => {
            if length > MAX_ARRAY_LENGTH {
                return Err(LayoutCheckError::Layout(format!(
                    "array length {length} exceeds the Phase 2 limit of {MAX_ARRAY_LENGTH} elements"
                )));
            }
            let (element_layout, element_copy) = type_layout_and_copy(
                element.to_type(),
                field_types,
                enum_payloads,
                nominal_names,
                resources,
                collections,
                visiting,
                cache,
            )?;
            let layout = array_layout(element_layout, length).map_err(|_| {
                LayoutCheckError::Layout("array layout overflows the target size".to_owned())
            })?;
            if layout.size > MAX_AGGREGATE_BYTES {
                return Err(LayoutCheckError::Layout(format!(
                    "array size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                    layout.size
                )));
            }
            Ok((layout, element_copy))
        }
        Type::Error => Ok((Layout { size: 8, align: 8 }, true)),
    }
}

fn is_untyped_numeric_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_) | ExprKind::FloatLit(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Neg,
            operand,
        } => matches!(operand.kind, ExprKind::IntLit(_) | ExprKind::FloatLit(_)),
        _ => false,
    }
}

fn binary_op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "and",
        BinaryOp::Or => "or",
    }
}

fn block_always_returns(block: &Block) -> bool {
    block.statements.iter().any(statement_always_returns)
}

fn statement_always_returns(statement: &Stmt) -> bool {
    match &statement.kind {
        StmtKind::Return { .. } => true,
        StmtKind::If {
            then_block,
            else_block: Some(else_block),
            ..
        } => block_always_returns(then_block) && block_always_returns(else_block),
        // A `with` suite definitely returns when the suite does
        // (P3.12, ADR-023): the scoped owner is cleaned up on the
        // shared return path from inside the suite exactly as on
        // fallthrough.
        StmtKind::With { body, .. } => block_always_returns(body),
        // A `match` definitely returns when every arm does (ADR-013);
        // an empty arm list never counts.
        StmtKind::Match { arms, .. } => {
            !arms.is_empty() && arms.iter().all(|arm| block_always_returns(&arm.body))
        }
        _ => false,
    }
}

#[cfg(test)]
mod canonical_identity {
    use super::*;

    fn checked() -> TypeInfo {
        let source = concat!(
            "enum Maybe:\n    None\n    Some(int)\n",
            "enum Outcome:\n    Ok(int)\n    Err(string)\n",
            "fn inspect(a: Option[int], b: Result[int, string], c: InputError, ",
            "d: JsonError, e: Termination, f: ConversionError) -> int:\n    return 0\n",
        );
        let file = yom_source::SourceFile::new(SourceId::from_index(0), "test.yom", source);
        let lexed = yom_lexer::lex(&file);
        assert!(lexed.diagnostics.is_empty());
        let parsed = yom_parser::parse(&lexed.tokens);
        assert!(parsed.diagnostics.is_empty());
        let resolved = yom_resolve::resolve_module(&parsed.module);
        assert!(resolved.diagnostics.is_empty());
        let result = check_module(&parsed.module, &resolved.resolution);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result.info
    }

    #[test]
    fn display_renames_preserve_bindings_and_cannot_forge_them() {
        let mut info = checked();
        for name in [
            "Option[int]",
            "Result[int, string]",
            "InputError",
            "ConversionError",
            "JsonError",
            "Termination",
        ] {
            let symbol = info.enum_by_name(name).unwrap().symbol;
            let ty = Type::Enum(symbol);
            let key = info.canonical_type_of(ty).unwrap();
            let (_, index) = info.builtin_enums[&symbol];
            info.enums[index].name = "renamed".into();
            assert_eq!(info.canonical_type_of(ty), Some(key));
            info.enums[index].template = Some(symbol);
            assert_eq!(info.canonical_type_of(ty), None);
        }
        let forgeries = [("Maybe", "Option[int]"), ("Outcome", "Result[int, string]")];
        for (user, forged) in forgeries {
            let item = info.enums.iter_mut().find(|e| e.name == user).unwrap();
            item.name = forged.into();
            let ty = Type::Enum(item.symbol);
            assert_eq!(info.canonical_type_of(ty), None);
        }
    }

    #[test]
    fn genuine_binding_does_not_override_bad_metadata() {
        let mut info = checked();
        let option = info.enum_by_name("Option[int]").unwrap().symbol;
        let result = info.enum_by_name("Result[int, string]").unwrap().symbol;
        let (_, index) = info.builtin_enums[&option];
        info.enums[index].variants[1].discriminant = 0;
        assert_eq!(info.canonical_type_of(Type::Enum(option)), None);
        let (_, index) = info.builtin_enums[&result];
        info.enums[index].variants[1].payload[0].ty = Type::int();
        assert_eq!(info.canonical_type_of(Type::Enum(result)), None);
    }
}
