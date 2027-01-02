//! Reference MIR interpreter: an independent execution oracle for verified
//! MIR. It captures stdout, reports traps with source spans and enforces step
//! and recursion limits to protect host tests.

// The env/fs adapters and the JSON engine are production dispatch
// targets for the verified `EnvOp` calls below.
mod env;
mod fs;
mod json;
mod process;

use std::collections::HashMap;
use std::ffi::OsString;

use yom_diagnostics::DiagnosticCode;
use yom_hir::{CallTarget, ParamMode, UnaryOp};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{
    ArithmeticError, ArithmeticOp, ArrayElement, CollectionInfo, CollectionOp, ConstValue, EnvOp,
    Layout, Primitive, Type, checked_binary, checked_neg,
};

use crate::ir::{
    BinaryOp, ContractTrapInput, Instruction, InstructionKind, IterMode, IterSourceKind,
    MAX_CONTRACT_DETAIL_LINE_BYTES, MirEnum, MirFunction, MirModule, Operand, TrapKind,
};
use crate::verify::VerifiedMir;

/// Configuration and entry points for the reference interpreter.
#[derive(Clone, Copy, Debug)]
pub struct Interpreter {
    step_limit: u64,
    recursion_limit: usize,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    /// Creates an interpreter with default limits (1,000,000 steps and 1024
    /// nested calls).
    pub const fn new() -> Self {
        Self {
            step_limit: 1_000_000,
            recursion_limit: 1024,
        }
    }

    /// Creates an interpreter with custom limits.
    pub const fn with_limits(step_limit: u64, recursion_limit: usize) -> Self {
        Self {
            step_limit,
            recursion_limit,
        }
    }

    /// Executes the module's `main` function on verified MIR.
    ///
    /// The stdin stream is deterministically empty (clean EOF), so
    /// `read_line` reports `EndOfInput` (ADR-020, P3.23).
    pub fn run_main(&self, module: &VerifiedMir) -> ExecutionResult {
        self.run_main_with_input(module, &mut std::io::empty())
    }

    /// Executes `main` with explicit contract-detail opt-in
    /// (ADR-025, P3.33), returning the usual execution result plus
    /// the structured detail when an eligible contract equality
    /// fails and `mode` enables it. Outcomes are identical to
    /// [`Interpreter::run_main`] in every mode: the detail never
    /// changes the trap kind, span, stdout or exit outcome, and no
    /// process environment is read or mutated. The stdin stream is
    /// deterministically empty, exactly as for `run_main`.
    pub fn run_main_with_details(
        &self,
        module: &VerifiedMir,
        mode: DetailMode,
    ) -> (ExecutionResult, Option<ContractDetail>) {
        self.run_main_with_input_and_details(module, &mut std::io::empty(), mode, &[], &[])
    }

    /// Executes `main` with an injectable stdin byte stream
    /// (ADR-020, P3.23), returning the usual execution result.
    ///
    /// Output printed before a read is already appended to the
    /// returned transcript when the read happens, and every
    /// `read_line` call in the run shares this one stream in order.
    pub fn run_main_with_input(
        &self,
        module: &VerifiedMir,
        input: &mut dyn std::io::Read,
    ) -> ExecutionResult {
        self.run_main_with_input_and_details(module, input, DetailMode::Off, &[], &[])
            .0
    }

    /// Executes `main` with explicit native argument injection
    /// (ADR-029), returning the usual execution result.
    ///
    /// `arguments` is the argument tail after the executable, as
    /// native units: each element is one argument exactly as the
    /// host supplied it, and excluding the executable is the
    /// caller's job. The interpreter never reads the host process
    /// arguments. Units are captured undecoded, so invalid text
    /// alone never fails startup; strict decoding belongs to the
    /// operation that materializes `Arguments` for Yom code. An
    /// empty or omitted injection (the default for `run_main`,
    /// `run_main_with_input`, `run_main_with_details` and every
    /// `run_test`) observes an empty argument list and allocates no
    /// snapshot. A non-empty injection is tracked like the native
    /// startup snapshot (one container allocation plus one per
    /// argument) and released before the leak check, so balanced
    /// accounting is unchanged. The environment is empty (see
    /// [`Interpreter::run_main_with_environment`]), and the stdin
    /// stream is deterministically empty, exactly as for
    /// `run_main`.
    pub fn run_main_with_arguments(
        &self,
        module: &VerifiedMir,
        arguments: &[OsString],
    ) -> ExecutionResult {
        self.run_main_with_input_and_details(
            module,
            &mut std::io::empty(),
            DetailMode::Off,
            arguments,
            &[],
        )
        .0
    }

    /// Executes `main` with explicit native argument and environment
    /// injection (ADR-029), returning the usual execution result.
    ///
    /// `arguments` has the same meaning as for
    /// [`Interpreter::run_main_with_arguments`]. `environment` is a
    /// child-only snapshot of native `(name, value)` pairs consulted
    /// by `env.get` in order (first match wins; host name case rules
    /// apply to the snapshot: case-insensitive on Windows, exact on
    /// Unix). The interpreter never reads or mutates the surrounding
    /// process environment, and the snapshot itself is host-side
    /// input, not tracked Yom storage: like a native `getenv` it
    /// allocates nothing in the tracked counters, while a present
    /// value still materializes as a tracked owned string inside
    /// `Ok(Some(_))`. Filesystem operations use the real filesystem
    /// exactly as for every other entry point. The stdin stream is
    /// deterministically empty, exactly as for `run_main`.
    ///
    /// Every other entry point (`run_main`, `run_main_with_input`,
    /// `run_main_with_details`, `run_main_with_arguments` and every
    /// `run_test`) defaults to an empty environment, in which every
    /// valid name is absent.
    pub fn run_main_with_environment(
        &self,
        module: &VerifiedMir,
        arguments: &[OsString],
        environment: &[(OsString, OsString)],
    ) -> ExecutionResult {
        self.run_main_with_input_and_details(
            module,
            &mut std::io::empty(),
            DetailMode::Off,
            arguments,
            environment,
        )
        .0
    }

    fn run_main_with_input_and_details(
        &self,
        module: &VerifiedMir,
        input: &mut dyn std::io::Read,
        detail_mode: DetailMode,
        arguments: &[OsString],
        environment: &[(OsString, OsString)],
    ) -> (ExecutionResult, Option<ContractDetail>) {
        // ADR-034: native foreign calls are unsupported here. The
        // module-wide preflight runs before any instruction (and
        // before entry-point lookup), so no stub value is produced
        // and no provider is ever invoked.
        if let Some(span) = first_foreign_call_span(module.module()) {
            return (
                ExecutionResult {
                    stdout: String::new(),
                    stderr: String::new(),
                    outcome: ExecutionOutcome::Unsupported {
                        code: DiagnosticCode::UNSUPPORTED_EXECUTION,
                        message: FOREIGN_UNSUPPORTED_MESSAGE.to_owned(),
                        span: Some(span),
                    },
                },
                None,
            );
        }
        /// Adapts the caller's borrowed reader to the runner's owned box.
        struct Borrowed<'x>(&'x mut (dyn std::io::Read + 'x));

        impl std::io::Read for Borrowed<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(buffer)
            }
        }

        let module = module.module();
        let Some(main) = module
            .functions
            .iter()
            .find(|function| function.name == "main")
        else {
            return (
                ExecutionResult {
                    stdout: String::new(),
                    stderr: String::new(),
                    outcome: ExecutionOutcome::InvalidEntry(
                        "entry point `main` was not found".to_owned(),
                    ),
                },
                None,
            );
        };
        let mut runner = Runner::with_input_and_environment(
            module,
            self.step_limit,
            self.recursion_limit,
            Box::new(Borrowed(input)),
            detail_mode,
            arguments,
            environment,
        );
        let result = runner
            .exec_function(main, Vec::new())
            .map(|(value, _)| value);
        let mut outcome = match result {
            Ok(None) => ExecutionOutcome::Exited { code: 0 },
            Ok(Some(Value::Int(value))) => ExecutionOutcome::Exited { code: value as u8 },
            Ok(Some(other)) => ExecutionOutcome::InternalError(format!(
                "entry point `main` returned a non-int value: {other:?}"
            )),
            Err(error) => error.into_outcome(self.step_limit, self.recursion_limit),
        };
        // ADR-029: release the injected startup snapshot before the
        // leak check, mirroring the native entry wrapper, which
        // frees its snapshot on the normal-return path first.
        runner.release_startup_arguments();
        if matches!(outcome, ExecutionOutcome::Exited { .. })
            && runner.allocations != runner.deallocations
        {
            outcome = ExecutionOutcome::InternalError(format!(
                "memory leak: {} allocation(s) still live after `main` returned",
                runner.allocations.saturating_sub(runner.deallocations)
            ));
        }
        let detail = runner.contract_detail.take();
        (
            ExecutionResult {
                stdout: runner.stdout,
                stderr: runner.stderr,
                outcome,
            },
            detail,
        )
    }

    /// Executes the test body at `test_index` in source order on verified MIR.
    pub fn run_test(&self, module: &VerifiedMir, test_index: usize) -> ExecutionResult {
        let module = module.module();
        // ADR-034 module-wide preflight, as for `main` above.
        if let Some(span) = first_foreign_call_span(module) {
            return ExecutionResult {
                stdout: String::new(),
                stderr: String::new(),
                outcome: ExecutionOutcome::Unsupported {
                    code: DiagnosticCode::UNSUPPORTED_EXECUTION,
                    message: FOREIGN_UNSUPPORTED_MESSAGE.to_owned(),
                    span: Some(span),
                },
            };
        }
        let Some(test) = module.tests.get(test_index) else {
            return ExecutionResult {
                stdout: String::new(),
                stderr: String::new(),
                outcome: ExecutionOutcome::InvalidEntry(format!(
                    "test index {test_index} does not exist"
                )),
            };
        };
        let mut runner = Runner::new(module, self.step_limit, self.recursion_limit);
        let result = runner
            .exec_function(&test.function, Vec::new())
            .map(|(value, _)| value);
        let mut outcome = match result {
            Ok(None) => ExecutionOutcome::Exited { code: 0 },
            Ok(Some(other)) => {
                ExecutionOutcome::InternalError(format!("void test returned a value: {other:?}"))
            }
            Err(error) => error.into_outcome(self.step_limit, self.recursion_limit),
        };
        if matches!(outcome, ExecutionOutcome::Exited { .. })
            && runner.allocations != runner.deallocations
        {
            outcome = ExecutionOutcome::InternalError(format!(
                "memory leak: {} allocation(s) still live after test returned",
                runner.allocations.saturating_sub(runner.deallocations)
            ));
        }
        ExecutionResult {
            stdout: runner.stdout,
            stderr: runner.stderr,
            outcome,
        }
    }
}

/// The observable result of interpreting one entry point.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionResult {
    /// Everything printed to stdout, in order.
    pub stdout: String,
    /// Diagnostic stream output, separate from normal program output.
    pub stderr: String,
    /// Normal exit, trap, limit or internal failure.
    pub outcome: ExecutionOutcome,
}

/// The outcome of a reference-interpreter execution.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecutionOutcome {
    /// Normal return; `code` is the low 8 bits of `main`'s `int` result (0 for
    /// `void`/tests).
    Exited {
        /// Linux-style process exit status.
        code: u8,
    },
    /// A checked trap was raised.
    Trapped {
        /// Trap category.
        kind: TrapKind,
        /// Source span of the trapping instruction/terminator.
        span: Option<SourceSpan>,
    },
    /// The step limit was exhausted (for example an infinite loop).
    StepLimitExceeded {
        /// Configured step limit.
        limit: u64,
    },
    /// The recursion limit was exceeded.
    RecursionLimitExceeded {
        /// Configured recursion depth limit.
        limit: usize,
    },
    /// The requested entry function or test does not exist.
    InvalidEntry(String),
    /// Execution is unsupported on this path (ADR-034): a native
    /// foreign call was found by the module preflight (or,
    /// defensively, during dispatch). This corresponds to
    /// `DiagnosticCode::UNSUPPORTED_EXECUTION` (`E0003`); no stub
    /// value is produced and no provider is invoked.
    Unsupported {
        /// Stable diagnostic code, always
        /// [`DiagnosticCode::UNSUPPORTED_EXECUTION`] (`E0003`).
        code: DiagnosticCode,
        /// Fixed unsupported-execution message.
        message: String,
        /// Span of the first foreign call instruction, when known.
        span: Option<SourceSpan>,
    },
    /// The verified MIR was internally inconsistent, violating verifier
    /// assumptions.
    InternalError(String),
}

/// Explicit per-run contract-detail selection for the interpreter
/// (ADR-025, P3.33). Native programs select the same modes through
/// the exact `YOM_CONTRACT_DETAILS` environment values; interpreter
/// callers pass the mode directly and no process environment is
/// read or mutated. `Off` is the default for every existing entry
/// point and never produces detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DetailMode {
    /// No detail is captured or returned.
    Off,
    /// Capture detail for the human-readable text encoding.
    Text,
    /// Capture detail for the structured JSON encoding.
    Json,
}

impl DetailMode {
    /// Returns whether this mode captures contract detail.
    pub const fn is_enabled(self) -> bool {
        matches!(self, Self::Text | Self::Json)
    }

    /// Maps a native runtime environment value to a mode: the exact
    /// strings `text` and `json` enable the matching mode, and every
    /// other value (including empty, differently-cased or padded
    /// spellings) means `Off`. This is a pure string mapping; it
    /// does not read the process environment.
    pub fn from_env_value(value: &str) -> Self {
        match value {
            "text" => Self::Text,
            "json" => Self::Json,
            _ => Self::Off,
        }
    }
}

/// The clause kind of a structured [`ContractDetail`], matching the
/// native JSON `kind` field spellings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContractDetailKind {
    /// A failed `requires` clause.
    Precondition,
    /// A failed `ensures` clause.
    Postcondition,
}

impl ContractDetailKind {
    /// Returns the stable `precondition`/`postcondition` spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Precondition => "precondition",
            Self::Postcondition => "postcondition",
        }
    }
}

/// One eligible scalar input of a [`ContractDetail`]: its label and
/// its canonical base-10 value at its declared width and signedness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractDetailInput {
    /// The input label (`amount`, `old(sender.balance)`, ...).
    pub label: String,
    /// The decimal value string (no leading zeros or `+`; zero is `0`).
    pub value: String,
}

/// Structured evidence for one failed eligible contract equality
/// (ADR-025, P3.33), matching the native detail fields value for
/// value. `left`/`right` and every input `value` are canonical
/// base-10 strings at the operand's declared width and signedness
/// (unsigned values encode losslessly through
/// `18446744073709551615`). The clause position is the `span` (use
/// the caller's source map for the 1-based line/column, exactly as
/// for trap spans); the render helpers apply the same 2048-byte
/// line bound as the native runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractDetail {
    /// Precondition or postcondition.
    pub kind: ContractDetailKind,
    /// The owning function's declared name.
    pub function: String,
    /// The clause span (keyword through expression).
    pub span: SourceSpan,
    /// The preserved left comparison operand, formatted.
    pub left: String,
    /// The preserved right comparison operand, formatted.
    pub right: String,
    /// Eligible inputs in predicate use order (at most four).
    pub inputs: Vec<ContractDetailInput>,
}

impl ContractDetail {
    /// Renders the exact text detail line (without its trailing LF):
    /// `contract details: left=L right=R` followed by ` LABEL=VALUE`
    /// per input. Returns `None` when the encoded line including LF
    /// would exceed 2048 bytes, in which case no line is emitted.
    pub fn render_text_line(&self) -> Option<String> {
        let mut line = format!("contract details: left={} right={}", self.left, self.right);
        for input in &self.inputs {
            line.push(' ');
            line.push_str(&input.label);
            line.push('=');
            line.push_str(&input.value);
        }
        (line.len() < MAX_CONTRACT_DETAIL_LINE_BYTES).then_some(line)
    }

    /// Renders the exact JSON detail object (without its trailing
    /// LF) for the 1-based clause `line`/`column`: version `v: 1`,
    /// `kind`, `function`, `line`, `column`, decimal-string `left`
    /// and `right`, and up to four `{label, value}` inputs. Returns
    /// `None` when the encoded line including LF would exceed 2048
    /// bytes, in which case no line is emitted.
    pub fn render_json_line(&self, line: usize, column: usize) -> Option<String> {
        let mut inputs = String::new();
        for (index, input) in self.inputs.iter().enumerate() {
            if index > 0 {
                inputs.push(',');
            }
            inputs.push_str(&format!(
                "{{\"label\":\"{}\",\"value\":\"{}\"}}",
                json_escape(&input.label),
                json_escape(&input.value)
            ));
        }
        let line_text = format!(
            "{{\"v\":1,\"kind\":\"{}\",\"function\":\"{}\",\"line\":{},\"column\":{},\"left\":\"{}\",\"right\":\"{}\",\"inputs\":[{}]}}",
            self.kind.as_str(),
            json_escape(&self.function),
            line,
            column,
            json_escape(&self.left),
            json_escape(&self.right),
            inputs
        );
        (line_text.len() < MAX_CONTRACT_DETAIL_LINE_BYTES).then_some(line_text)
    }
}

/// Escapes a string for the JSON detail encoding: quotes, backslashes
/// and control characters are escaped; everything else (including
/// non-ASCII UTF-8) passes through unchanged.
fn json_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            character if (character as u32) < 0x20 => {
                escaped.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => escaped.push(character),
        }
    }
    escaped
}

/// Errors are variant indices in the pair's verified nominal error type.
fn convert_number(input: Value, destination: Primitive) -> Result<Value, usize> {
    let integer = |n: i128| {
        if destination.is_signed_integer() {
            Value::Int(n as i64)
        } else {
            Value::Uint(n as u64)
        }
    };
    let n = match input {
        Value::Int(n) => i128::from(n),
        Value::Uint(n) => i128::from(n),
        Value::F32(_) if destination == Primitive::F32 => return Ok(input),
        Value::F32(x) => return convert_float(f64::from(x), destination, integer),
        Value::F64(x) => return convert_float(x, destination, integer),
        _ => unreachable!("verified numeric conversion"),
    };
    if let Some((min, max)) = destination.integer_range() {
        return (min..=max).contains(&n).then(|| integer(n)).ok_or(0);
    }
    let magnitude = n.unsigned_abs();
    let single = destination == Primitive::F32;
    let precision = if single { 24 } else { 53 };
    if magnitude != 0 && 128 - magnitude.leading_zeros() - magnitude.trailing_zeros() > precision {
        return Err(2);
    }
    Ok(if single {
        Value::F32(n as f32)
    } else {
        Value::F64(n as f64)
    })
}

fn convert_float(
    x: f64,
    destination: Primitive,
    integer: impl FnOnce(i128) -> Value,
) -> Result<Value, usize> {
    if matches!(destination, Primitive::Float | Primitive::F64) {
        return Ok(Value::F64(x));
    }
    if !x.is_finite() {
        return Err(0);
    }
    if destination == Primitive::F32 {
        if x.abs() > f64::from(f32::MAX) {
            return Err(1);
        }
        let narrowed = x as f32;
        return (f64::from(narrowed).to_bits() == x.to_bits())
            .then_some(Value::F32(narrowed))
            .ok_or(2);
    }
    let (min, max) = destination.integer_range().expect("verified integer");
    // Rust saturates the cast. Compare in i128 to keep both 64-bit maxima exact.
    if (x.floor() as i128) < min || (x.ceil() as i128) > max {
        return Err(1);
    }
    if x.fract() != 0.0 {
        return Err(2);
    }
    Ok(integer(x as i128))
}

/// Formats one interpreter scalar at its declared integer width and
/// signedness (ADR-025, P3.33): the low `width` bits are taken, then
/// sign-extended for signed types or read unsigned otherwise, and
/// rendered in canonical base 10. This mirrors the native path,
/// where codegen sign/zero-extends the operand to 64 bits and the
/// runtime prints the resulting `int64_t`/`uint64_t`.
fn format_integer_detail(value: &Value, primitive: Primitive) -> Option<String> {
    let raw = match value {
        Value::Int(value) => *value as u64,
        Value::Uint(value) => *value,
        _ => return None,
    };
    let width = primitive.bit_width()?;
    if primitive.is_signed_integer() {
        if width == 64 {
            Some((raw as i64).to_string())
        } else {
            let bits = raw & ((1u64 << width) - 1);
            let signed = if bits & (1u64 << (width - 1)) != 0 {
                i128::from(bits as i64) - (1i128 << width)
            } else {
                i128::from(bits as i64)
            };
            Some(signed.to_string())
        }
    } else {
        let bits = if width == 64 {
            raw
        } else {
            raw & ((1u64 << width) - 1)
        };
        Some(bits.to_string())
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Bool(bool),
    Int(i64),
    Uint(u64),
    F32(f32),
    F64(f64),
    /// Uninitialized placeholder inside a zeroed aggregate.
    Uninit,
    /// Owned UTF-8 heap string handle.
    String(u64),
    /// Owned growable byte buffer handle.
    Buffer(u64),
    /// Owned struct payload handle.
    Struct {
        /// Heap allocation ID.
        id: u64,
        /// Struct type symbol.
        ty: SymbolId,
    },
    /// Owned enum payload handle (P3.06).
    Enum {
        /// Heap allocation ID.
        id: u64,
        /// Enum type symbol.
        ty: SymbolId,
    },
    /// Owned fixed-size array payload handle.
    Array {
        /// Heap allocation ID.
        id: u64,
        /// Element type.
        element: ArrayElement,
        /// Element count.
        length: usize,
    },
    /// Owned collection handle (ADR-040).
    Collection(u64),
    /// Owned sealed `Arguments` handle (ADR-029): an ordered vector
    /// of owned, validated strings, separate from raw startup units.
    Arguments(u64),
    /// Owned sealed `ProcessOutput` handle (ADR-029): independent
    /// stdout/stderr byte streams plus a termination record.
    ProcessOutput(u64),
    /// Owned sealed `Child` handle (ADR-031): the interactive
    /// direct-child owner. The live process state sits in the
    /// runner's side table under the same heap id; the handle is
    /// movable but never cloneable.
    Child(u64),
    /// Owned sealed `JsonValue` handle (ADR-030): immutable compact
    /// JSON bytes plus a preorder node table, counting three tracked
    /// allocations (container, compact bytes, node table).
    Json(u64),
}

#[derive(Clone, Debug)]
enum HeapObject {
    String(String),
    Buffer {
        bytes: Vec<u8>,
        capacity: usize,
    },
    Struct {
        fields: Vec<Value>,
    },
    Enum {
        /// Active variant index in declaration order.
        variant_index: usize,
        /// Active variant payload values in declaration order.
        fields: Vec<Value>,
    },
    Array {
        values: Vec<Value>,
    },
    Collection {
        info: CollectionInfo,
        elements: Vec<Value>,
        capacity: usize,
        // Map/Set tables use parallel slot storage; List uses `elements`
        // as an ordered vector. These stay empty for List.
        states: Vec<u8>,
        keys: Vec<Option<Value>>,
        values: Vec<Option<Value>>,
    },
    /// Sealed `Arguments` owns validated text, unlike the raw startup snapshot.
    Arguments {
        entries: Vec<String>,
    },
    /// Sealed `ProcessOutput` storage (ADR-029): two independent
    /// byte streams and the child's termination record (`Exited`
    /// when `signaled` is false, `Signaled` when it is true; `code`
    /// is the exit status or signal number).
    ProcessOutput {
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        signaled: bool,
        code: i64,
    },
    /// Sealed `Child` heap marker (ADR-031). The live owner
    /// (`process::InteractiveChild`, holding the real child and
    /// its nonblocking pipe ends) is keyed by this allocation id
    /// in the runner's side table, outside the clonable heap
    /// enum. Dropping this marker removes and drops that owner,
    /// running its best-effort cleanup exactly once.
    Child,
    /// Sealed `JsonValue` storage (ADR-030): the private engine
    /// value owning the compact bytes and preorder node table.
    JsonValue {
        value: json::JsonValue,
    },
}

impl Value {
    fn from_const(value: &ConstValue) -> Result<Self, RunError> {
        match value {
            ConstValue::Bool(value) => Ok(Self::Bool(*value)),
            ConstValue::Int(value) => Ok(Self::Int(*value)),
            ConstValue::Uint(value) => Ok(Self::Uint(*value)),
            ConstValue::Float32(value) => Ok(Self::F32(*value)),
            ConstValue::Float64(value) => Ok(Self::F64(*value)),
            ConstValue::String(_) => Err(RunError::Internal(
                "raw string constant in executable MIR; string literals must be lowered \
                 to owned MakeString handles"
                    .to_owned(),
            )),
        }
    }

    fn format_for_print(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Uint(value) => value.to_string(),
            Self::F32(value) => format_float_g((*value).into()),
            Self::F64(value) => format_float_g(*value),
            Self::Uninit => "<uninit>".to_owned(),
            Self::String(_)
            | Self::Buffer(_)
            | Self::Struct { .. }
            | Self::Enum { .. }
            | Self::Array { .. }
            | Self::Collection(_)
            | Self::Arguments(_)
            | Self::ProcessOutput(_)
            | Self::Child(_)
            | Self::Json(_) => "<handle>".to_owned(),
        }
    }
}

/// Formats a float using the canonical Phase 1 `%g` format (precision 6).
///
/// This matches the native runtime's `printf("%g", (double)value)` exactly:
/// six significant digits, trailing fractional zeros removed, fixed notation
/// for decimal exponents -4..=5 and signed two-digit scientific exponents
/// otherwise. Both `f32` and `f64` are formatted after exact promotion to
/// `f64`, matching C's default-argument promotion of `float` in `printf`.
fn format_float_g(value: f64) -> String {
    if value.is_nan() {
        return if value.is_sign_negative() {
            "-nan".to_owned()
        } else {
            "nan".to_owned()
        };
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-inf".to_owned()
        } else {
            "inf".to_owned()
        };
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }

    const PRECISION: usize = 6;
    let negative = value.is_sign_negative();
    let magnitude = value.abs();
    let scientific = format!("{:.*e}", PRECISION - 1, magnitude);
    let (mantissa, exponent_text) = scientific
        .split_once('e')
        .expect("scientific formatting includes an exponent");
    let exponent: i32 = exponent_text
        .parse()
        .expect("scientific exponent is an integer");
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
    debug_assert_eq!(digits.len(), PRECISION);

    let rendered = if (-4..PRECISION as i32).contains(&exponent) {
        let point = exponent + 1;
        if point <= 0 {
            let mut fraction = "0".repeat((-point) as usize);
            fraction.push_str(&digits);
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                "0".to_owned()
            } else {
                format!("0.{fraction}")
            }
        } else if point as usize >= digits.len() {
            digits
        } else {
            let (integer, fraction) = digits.split_at(point as usize);
            let fraction = fraction.trim_end_matches('0');
            if fraction.is_empty() {
                integer.to_owned()
            } else {
                format!("{integer}.{fraction}")
            }
        }
    } else {
        let fraction = digits[1..].trim_end_matches('0');
        let mantissa = if fraction.is_empty() {
            digits[..1].to_owned()
        } else {
            format!("{}.{}", &digits[..1], fraction)
        };
        let sign = if exponent < 0 { '-' } else { '+' };
        let absolute = exponent.unsigned_abs();
        format!("{mantissa}e{sign}{absolute:02}")
    };

    if negative {
        format!("-{rendered}")
    } else {
        rendered
    }
}

/// Maximum read-line payload in bytes, excluding the terminator
/// (ADR-020, P3.23).
const MAX_LINE_PAYLOAD: usize = 65_536;

/// Reads one line from `reader` under the ADR-020 rules, returning
/// `Ok(text)` or the `InputError` tag (0 `EndOfInput`, 1 `Io`,
/// 2 `InvalidText`, 3 `LineTooLong`) to report.
///
/// One LF terminates the line; at most one immediately preceding CR
/// is removed with it. Clean EOF after bytes returns that final line
/// once (no stripping); EOF with no bytes is `EndOfInput`. At most
/// `MAX_LINE_PAYLOAD + 1` bytes are retained (the extra byte allows a
/// CR before LF); further bytes latch `excess` while draining through
/// LF/EOF so the next read starts at the next line. Any stream
/// failure, including during drain, is `Io`; length is judged before
/// encoding, so an over-long or excess line is `LineTooLong` even if
/// its bytes are also malformed, and a completed in-limit line with
/// malformed UTF-8 is `InvalidText`; U+0000 is ordinary data.
fn read_line_from(reader: &mut dyn std::io::Read) -> Result<String, usize> {
    const END_OF_INPUT: usize = 0;
    const IO: usize = 1;
    const INVALID_TEXT: usize = 2;
    const LINE_TOO_LONG: usize = 3;

    let mut retained: Vec<u8> = Vec::new();
    let mut any_bytes = false;
    let mut excess = false;
    let mut byte = [0u8; 1];
    let finish = |payload: &[u8]| -> Result<String, usize> {
        match std::str::from_utf8(payload) {
            Ok(text) => Ok(text.to_owned()),
            _ => Err(INVALID_TEXT),
        }
    };
    loop {
        match reader.read(&mut byte) {
            Ok(0) => {
                if !any_bytes {
                    return Err(END_OF_INPUT);
                }
                if excess || retained.len() > MAX_LINE_PAYLOAD {
                    return Err(LINE_TOO_LONG);
                }
                return finish(&retained);
            }
            Ok(_) => {
                any_bytes = true;
                let next = byte[0];
                if next == b'\n' {
                    if retained.last() == Some(&b'\r') {
                        retained.pop();
                    }
                    if excess || retained.len() > MAX_LINE_PAYLOAD {
                        return Err(LINE_TOO_LONG);
                    }
                    return finish(&retained);
                }
                if retained.len() < MAX_LINE_PAYLOAD + 1 {
                    retained.push(next);
                } else {
                    // Latch without growing any counter or buffer.
                    excess = true;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(IO),
        }
    }
}

/// Fixed message for interpreter-unsupported native foreign calls
/// (ADR-034; `DiagnosticCode::UNSUPPORTED_EXECUTION`, `E0003`).
const FOREIGN_UNSUPPORTED_MESSAGE: &str =
    "native foreign calls are not supported by the interpreter";

/// Returns the span of the first `CallTarget::Foreign` call
/// instruction in module function order, then test order (ADR-034
/// interpreter preflight; the span is the call instruction's span).
fn first_foreign_call_span(module: &MirModule) -> Option<SourceSpan> {
    for function in &module.functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                if matches!(
                    instruction.kind,
                    InstructionKind::Call {
                        target: CallTarget::Foreign(_),
                        ..
                    }
                ) {
                    return Some(instruction.span);
                }
            }
        }
    }
    for test in &module.tests {
        for block in &test.function.blocks {
            for instruction in &block.instructions {
                if matches!(
                    instruction.kind,
                    InstructionKind::Call {
                        target: CallTarget::Foreign(_),
                        ..
                    }
                ) {
                    return Some(instruction.span);
                }
            }
        }
    }
    None
}

#[derive(Debug)]
enum RunError {
    Trap {
        kind: TrapKind,
        span: Option<SourceSpan>,
    },
    StepLimit,
    RecursionLimit,
    Unsupported {
        code: DiagnosticCode,
        message: String,
        span: Option<SourceSpan>,
    },
    Internal(String),
}

impl RunError {
    fn into_outcome(self, step_limit: u64, recursion_limit: usize) -> ExecutionOutcome {
        match self {
            Self::Trap { kind, span } => ExecutionOutcome::Trapped { kind, span },
            Self::StepLimit => ExecutionOutcome::StepLimitExceeded { limit: step_limit },
            Self::RecursionLimit => ExecutionOutcome::RecursionLimitExceeded {
                limit: recursion_limit,
            },
            Self::Unsupported {
                code,
                message,
                span,
            } => ExecutionOutcome::Unsupported {
                code,
                message,
                span,
            },
            Self::Internal(message) => ExecutionOutcome::InternalError(message),
        }
    }
}

struct Runner<'a, 'i> {
    module: &'a MirModule,
    stdout: String,
    stderr: String,
    steps: u64,
    step_limit: u64,
    call_depth: usize,
    recursion_limit: usize,
    heap: HashMap<u64, HeapObject>,
    next_allocation: u64,
    allocations: u64,
    deallocations: u64,
    /// The one stdin stream shared by every `read_line` call in this
    /// run (ADR-020): empty for ordinary entry points, the caller's
    /// injected reader for `run_main_with_input`.
    input: Box<dyn std::io::Read + 'i>,
    /// Explicit contract-detail selection for this run (ADR-025,
    /// P3.33): `Off` for every ordinary entry point.
    detail_mode: DetailMode,
    /// The structured detail captured at a `ContractTrap`, when the
    /// run opted in. A trap is terminal, so at most one is captured.
    contract_detail: Option<ContractDetail>,
    /// Native units remain undecoded until requested by Yom code.
    startup_arguments: Vec<OsString>,
    /// Child-only injected environment consulted by `env.get`:
    /// empty for every default entry point, so every valid name is
    /// absent unless the caller injected entries through
    /// `run_main_with_environment`. The host process environment
    /// is never read or mutated, and the snapshot is untracked
    /// host input (like the injected stdin stream), never counted
    /// as Yom storage.
    environment: env::InjectedEnvironment,
    /// Live interactive children (ADR-031), keyed by the heap id
    /// of their sealed `Child` marker allocation. Kept outside
    /// the heap enum because the owners hold non-clonable OS
    /// process/pipe handles; abandoned runners drop this table
    /// last-to-first with the runner, and each owner's `Drop`
    /// performs its best-effort cleanup.
    children: HashMap<u64, process::InteractiveChild>,
    /// Test-only record of heap handle drops in execution order, used
    /// to pin deterministic cleanup order against the native runtime.
    #[cfg(test)]
    drop_trace: Vec<u64>,
}

/// The fully validated destination of one JSON `Result` operation
/// (ADR-030): the result enum symbol with its canonical `Ok`/`Err`
/// indices, and the canonical `JsonError` enum identity resolved
/// through the result's `Err` payload. Every JSON operation
/// resolves this before reading its operands or allocating, so a
/// forged destination has no effect and no tracked allocation.
struct JsonResultDestination {
    dest_local: crate::ir::LocalId,
    result_symbol: SymbolId,
    ok_index: usize,
    err_index: usize,
    json_symbol: SymbolId,
    json_info: MirEnum,
}

/// Which retention mode one process-launch dispatch uses: the
/// uncapped `run`, `run_with_limit` with its caller budget, or
/// `run_streamed` inheriting the parent streams and retaining
/// nothing.
enum ProcessRunMode {
    Uncapped,
    Limited(i64),
    Streamed,
}

/// The operands of one `process.stdout`/`process.stderr`
/// accessor call, bundled so the dispatch helper stays within
/// the argument budget of its sibling operations.
struct ProcessStreamArgs<'v> {
    dest: Option<crate::ir::LocalId>,
    values: &'v [Value],
    modes: &'v [ParamMode],
    name: &'v str,
    stderr_stream: bool,
}

/// Which boolean query one interactive-child dispatch answers
/// (ADR-031): `exited`, `done`, or `stdin_closed`.
#[derive(Clone, Copy)]
enum ProcessChildBoolQuery {
    Exited,
    Done,
    StdinClosed,
}

/// The operands of one interactive boolean-query call, bundled
/// so the dispatch helper stays within the argument budget of
/// its sibling operations (the `ProcessStreamArgs` precedent).
struct ProcessChildBoolArgs<'v> {
    dest: Option<crate::ir::LocalId>,
    values: &'v [Value],
    modes: &'v [ParamMode],
    name: &'v str,
    query: ProcessChildBoolQuery,
}

/// The operands of one `finish`/`cancel` call, bundled likewise
/// so the shared dispatch helper stays within the argument budget.
struct ProcessFinishArgs<'v> {
    dest: Option<crate::ir::LocalId>,
    values: &'v [Value],
    modes: &'v [ParamMode],
    name: &'v str,
    cancel: bool,
}

impl<'a, 'i> Runner<'a, 'i> {
    fn new(module: &'a MirModule, step_limit: u64, recursion_limit: usize) -> Self {
        Self::with_input(
            module,
            step_limit,
            recursion_limit,
            Box::new(std::io::empty()),
            DetailMode::Off,
            &[],
        )
    }

    fn with_input(
        module: &'a MirModule,
        step_limit: u64,
        recursion_limit: usize,
        input: Box<dyn std::io::Read + 'i>,
        detail_mode: DetailMode,
        arguments: &[OsString],
    ) -> Self {
        Self::with_input_and_environment(
            module,
            step_limit,
            recursion_limit,
            input,
            detail_mode,
            arguments,
            &[],
        )
    }

    fn with_input_and_environment(
        module: &'a MirModule,
        step_limit: u64,
        recursion_limit: usize,
        input: Box<dyn std::io::Read + 'i>,
        detail_mode: DetailMode,
        arguments: &[OsString],
        environment: &[(OsString, OsString)],
    ) -> Self {
        let mut runner = Self {
            module,
            stdout: String::new(),
            stderr: String::new(),
            steps: 0,
            step_limit,
            call_depth: 0,
            recursion_limit,
            heap: HashMap::new(),
            next_allocation: 1,
            allocations: 0,
            deallocations: 0,
            input,
            detail_mode,
            contract_detail: None,
            startup_arguments: arguments.to_vec(),
            environment: env::InjectedEnvironment::new(environment.to_vec()),
            children: HashMap::new(),
            #[cfg(test)]
            drop_trace: Vec::new(),
        };
        if !arguments.is_empty() {
            runner.allocations += 1 + arguments.len() as u64;
        }
        runner
    }

    fn release_startup_arguments(&mut self) {
        let snapshot = std::mem::take(&mut self.startup_arguments);
        if !snapshot.is_empty() {
            self.deallocations += 1 + snapshot.len() as u64;
        }
    }

    /// Slot capacity of a native arguments array holding `len` entries:
    /// zero while empty, four on the first append, then doubled whenever
    /// full. This is the one growth rule shared by clone, startup
    /// materialization and `__env_append`; the interpreter's `Vec`
    /// capacity is never consulted.
    fn arguments_capacity(len: usize) -> usize {
        if len == 0 {
            0
        } else {
            len.checked_next_power_of_two().unwrap_or(usize::MAX).max(4)
        }
    }

    /// Accounts for one native array allocation when appending to a list
    /// of `len_before` entries fills its current array (freeing the
    /// retired array when one existed), mirroring `yom_arguments_append`
    /// and the replacement counts in [`Self::allocate_arguments`].
    fn note_arguments_growth(&mut self, len_before: usize) {
        let capacity = Self::arguments_capacity(len_before);
        if len_before >= capacity {
            self.allocations += 1;
            if capacity > 0 {
                self.deallocations += 1;
            }
        }
    }

    /// Native clone appends strings into an array starting at four slots.
    /// Each doubling frees the preceding array; Rust Vec capacity is unrelated.
    fn allocate_arguments(&mut self, entries: Vec<String>) -> Value {
        self.allocations += entries.len() as u64;
        if !entries.is_empty() {
            let replacements = entries.len().div_ceil(4).next_power_of_two().ilog2();
            self.allocations += 1 + u64::from(replacements);
            self.deallocations += u64::from(replacements);
        }
        Value::Arguments(self.allocate(HeapObject::Arguments { entries }))
    }

    /// Counts the output record, two buffer headers and one capacity allocation
    /// per non-empty captured stream, mirroring native buffer
    /// storage. Empty streams own no capacity allocation.
    fn allocate_process_output(
        &mut self,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        signaled: bool,
        code: i64,
    ) -> Value {
        self.allocations += 2 + u64::from(!stdout.is_empty()) + u64::from(!stderr.is_empty());
        Value::ProcessOutput(self.allocate(HeapObject::ProcessOutput {
            stdout,
            stderr,
            signaled,
            code,
        }))
    }

    /// Registers one interactive child owner (ADR-031) under a
    /// fresh tracked heap id, mirroring the native sealed storage
    /// (`yom_child_drop` frees exactly this shape): the child
    /// container is the one `allocate` allocation, plus the two
    /// chunk buffer headers. Both latest chunks start empty, so
    /// no capacity allocation is counted yet; capacities join and
    /// leave with pump replacements (see
    /// [`Self::account_child_chunk_replacement`]). The live pipe
    /// ends themselves are host resources, not tracked storage.
    fn allocate_child(&mut self, child: process::InteractiveChild) -> Value {
        self.allocations += 2;
        let id = self.allocate(HeapObject::Child);
        self.children.insert(id, child);
        Value::Child(id)
    }

    /// Counts one valid pump's chunk replacement with the native
    /// event shape (`yom_child_replace_chunks`): two fresh chunk
    /// headers are allocated and the previous chunk storage (two
    /// headers plus one capacity per nonempty chunk) is freed,
    /// then a capacity allocation joins for each nonempty new
    /// chunk a step read into the replacement buffers. A live
    /// child therefore holds 3..=5 tracked allocations: the container,
    /// two headers and any capacities. `LiveAllocations` changes by
    /// the difference in the number of nonempty chunks.
    fn account_child_chunk_replacement(
        &mut self,
        old_nonempty: [bool; 2],
        new_nonempty: [bool; 2],
    ) {
        self.allocations += 2 + u64::from(new_nonempty[0]) + u64::from(new_nonempty[1]);
        self.deallocations += 2 + u64::from(old_nonempty[0]) + u64::from(old_nonempty[1]);
    }

    /// Capacity of one native buffer clone holding `length` bytes:
    /// zero while empty, eight for the first byte, then doubled.
    /// Shared by buffer cloning and the independent stream copies
    /// returned by `process.stdout`/`process.stderr`, whose native
    /// counterparts allocate exactly this way.
    fn buffer_clone_capacity(length: usize) -> Result<usize, RunError> {
        if length == 0 {
            return Ok(0);
        }
        let mut capacity = 8usize;
        while capacity < length {
            capacity = capacity
                .checked_mul(2)
                .ok_or_else(|| RunError::Internal("buffer clone capacity overflow".to_owned()))?;
        }
        Ok(capacity)
    }

    /// Counts a sealed `JsonValue` owner as its three native tracked
    /// allocations (container, compact bytes and node table),
    /// mirroring native `yom_json_parse` success, `yom_json_clone`
    /// and present `field`/`at` extraction. The engine's internal
    /// `Vec` growth is untracked scratch, exactly like native parse
    /// scratch that is freed before the owner is handed over; only
    /// the finished owner's container, bytes and table count.
    fn allocate_json_value(&mut self, value: json::JsonValue) -> Value {
        self.allocations += 2;
        Value::Json(self.allocate(HeapObject::JsonValue { value }))
    }

    fn allocate(&mut self, object: HeapObject) -> u64 {
        let id = self.next_allocation;
        self.next_allocation += 1;
        self.heap.insert(id, object);
        self.allocations += 1;
        id
    }

    fn text_of(&self, id: u64) -> Result<String, RunError> {
        match self.heap.get(&id) {
            Some(HeapObject::String(text)) => Ok(text.clone()),
            _ => Err(RunError::Internal(format!("invalid string handle {id}"))),
        }
    }

    fn clone_value(&mut self, value: &Value) -> Result<Value, RunError> {
        match value {
            Value::Bool(_) | Value::Int(_) | Value::Uint(_) | Value::F32(_) | Value::F64(_) => {
                Ok(value.clone())
            }
            Value::Uninit => Ok(Value::Uninit),
            Value::String(id) => {
                let text = self.text_of(*id)?;
                let new_id = self.allocate(HeapObject::String(text));
                Ok(Value::String(new_id))
            }
            Value::Buffer(id) => {
                let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get(id) else {
                    return Err(RunError::Internal(format!("invalid buffer handle {id}")));
                };
                let bytes = bytes.clone();
                // Native `yom_buffer_clone` allocates a new buffer handle and,
                // when non-empty, one rounded-up capacity allocation.
                let capacity = Self::buffer_clone_capacity(bytes.len())?;
                if capacity > 0 {
                    self.allocations += 1;
                }
                let new_id = self.allocate(HeapObject::Buffer { bytes, capacity });
                Ok(Value::Buffer(new_id))
            }
            Value::Struct { id, ty } => {
                let Some(HeapObject::Struct { fields, .. }) = self.heap.get(id) else {
                    return Err(RunError::Internal(format!("invalid struct handle {id}")));
                };
                let fields = fields.clone();
                let mut cloned = Vec::with_capacity(fields.len());
                for field in &fields {
                    cloned.push(self.clone_value(field)?);
                }
                let new_id = self.allocate(HeapObject::Struct { fields: cloned });
                Ok(Value::Struct {
                    id: new_id,
                    ty: *ty,
                })
            }
            Value::Enum { id, ty } => {
                let Some(HeapObject::Enum {
                    variant_index,
                    fields,
                }) = self.heap.get(id)
                else {
                    return Err(RunError::Internal(format!("invalid enum handle {id}")));
                };
                let variant_index = *variant_index;
                let fields = fields.clone();
                let mut cloned = Vec::with_capacity(fields.len());
                for field in &fields {
                    cloned.push(self.clone_value(field)?);
                }
                let new_id = self.allocate(HeapObject::Enum {
                    variant_index,
                    fields: cloned,
                });
                Ok(Value::Enum {
                    id: new_id,
                    ty: *ty,
                })
            }
            Value::Array {
                id,
                element,
                length,
            } => {
                let Some(HeapObject::Array { values, .. }) = self.heap.get(id) else {
                    return Err(RunError::Internal(format!("invalid array handle {id}")));
                };
                let values = values.clone();
                let mut cloned = Vec::with_capacity(values.len());
                for value in &values {
                    cloned.push(self.clone_value(value)?);
                }
                let new_id = self.allocate(HeapObject::Array { values: cloned });
                Ok(Value::Array {
                    id: new_id,
                    element: *element,
                    length: *length,
                })
            }
            Value::Arguments(id) => {
                let Some(HeapObject::Arguments { entries }) = self.heap.get(id) else {
                    return Err(RunError::Internal(format!("invalid arguments handle {id}")));
                };
                // Deep clone: fresh container and entry storage, so
                // the copy stays valid after the original is dropped
                // and later growth of either never aliases the other.
                let entries = entries.clone();
                Ok(self.allocate_arguments(entries))
            }
            Value::ProcessOutput(id) => {
                let Some(HeapObject::ProcessOutput {
                    stdout,
                    stderr,
                    signaled,
                    code,
                }) = self.heap.get(id)
                else {
                    return Err(RunError::Internal(format!(
                        "invalid process output handle {id}"
                    )));
                };
                let (stdout, stderr, signaled, code) =
                    (stdout.clone(), stderr.clone(), *signaled, *code);
                Ok(self.allocate_process_output(stdout, stderr, signaled, code))
            }
            Value::Json(id) => {
                let Some(HeapObject::JsonValue { value }) = self.heap.get(id) else {
                    return Err(RunError::Internal(format!(
                        "invalid json value handle {id}"
                    )));
                };
                // Deep clone: fresh container, compact bytes and node
                // table, so the copy stays valid after the original
                // is dropped and counts its own three allocations.
                let value = value.clone();
                Ok(self.allocate_json_value(value))
            }
            Value::Collection(id) => {
                let Some(HeapObject::Collection {
                    info,
                    elements,
                    capacity,
                    states,
                    keys,
                    values,
                }) = self.heap.get(id)
                else {
                    return Err(RunError::Internal(format!(
                        "invalid collection handle {id}"
                    )));
                };
                let info = info.clone();
                let capacity = *capacity;
                let source_states = states.clone();
                let source_elements = elements.clone();
                let source_keys = keys.clone();
                let source_values = values.clone();
                let mut cloned_elements = Vec::with_capacity(source_elements.len());
                for element in &source_elements {
                    cloned_elements.push(self.clone_value(element)?);
                }
                let mut cloned_keys = Vec::with_capacity(source_keys.len());
                for key in &source_keys {
                    cloned_keys.push(match key {
                        Some(value) => Some(self.clone_value(value)?),
                        None => None,
                    });
                }
                let mut cloned_values = Vec::with_capacity(source_values.len());
                for value in &source_values {
                    cloned_values.push(match value {
                        Some(value) => Some(self.clone_value(value)?),
                        None => None,
                    });
                }
                if capacity > 0 {
                    self.allocations += 1;
                }
                let new_id = self.allocate(HeapObject::Collection {
                    info,
                    elements: cloned_elements,
                    capacity,
                    states: source_states,
                    keys: cloned_keys,
                    values: cloned_values,
                });
                Ok(Value::Collection(new_id))
            }
            Value::Child(_) => Err(RunError::Internal("`Child` is never cloneable".to_owned())),
        }
    }

    fn drop_value(&mut self, value: Value) -> Result<(), RunError> {
        #[cfg(test)]
        self.record_drop_trace(&value);
        match value {
            Value::Bool(_)
            | Value::Int(_)
            | Value::Uint(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Uninit => Ok(()),
            Value::String(id) => {
                if self.heap.remove(&id).is_none() {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid string handle {id}"
                    )));
                }
                self.deallocations += 1;
                Ok(())
            }
            Value::Buffer(id) => {
                let Some(HeapObject::Buffer { capacity, .. }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid buffer handle {id}"
                    )));
                };
                if capacity > 0 {
                    self.deallocations += 1;
                }
                self.deallocations += 1;
                Ok(())
            }
            Value::Struct { id, .. } => {
                let Some(HeapObject::Struct { fields, .. }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid struct handle {id}"
                    )));
                };
                self.deallocations += 1;
                for field in fields.into_iter().rev() {
                    self.drop_value(field)?;
                }
                Ok(())
            }
            Value::Enum { id, .. } => {
                let Some(HeapObject::Enum { fields, .. }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid enum handle {id}"
                    )));
                };
                self.deallocations += 1;
                // Only the active variant's payload fields exist here;
                // inactive union slots are never inspected.
                for field in fields.into_iter().rev() {
                    self.drop_value(field)?;
                }
                Ok(())
            }
            Value::Array { id, .. } => {
                let Some(HeapObject::Array { values, .. }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid array handle {id}"
                    )));
                };
                self.deallocations += 1;
                for value in values.into_iter().rev() {
                    self.drop_value(value)?;
                }
                Ok(())
            }
            Value::Arguments(id) => {
                let Some(HeapObject::Arguments { entries }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid arguments handle {id}"
                    )));
                };
                self.deallocations += entries.len() as u64 + 1 + u64::from(!entries.is_empty());
                Ok(())
            }
            Value::ProcessOutput(id) => {
                let Some(HeapObject::ProcessOutput { stdout, stderr, .. }) = self.heap.remove(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid process output handle {id}"
                    )));
                };
                // Output record, both buffer headers and their capacity storage.
                self.deallocations +=
                    3 + u64::from(!stdout.is_empty()) + u64::from(!stderr.is_empty());
                Ok(())
            }
            Value::Json(id) => {
                let Some(HeapObject::JsonValue { .. }) = self.heap.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid json value handle {id}"
                    )));
                };
                // Container, compact bytes and node table: exactly
                // the three allocations `allocate_json_value` counted.
                self.deallocations += 3;
                Ok(())
            }
            Value::Collection(id) => {
                let Some(HeapObject::Collection {
                    info,
                    elements,
                    capacity,
                    states,
                    keys,
                    values,
                }) = self.heap.remove(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid collection handle {id}"
                    )));
                };
                self.deallocations += 1;
                if capacity > 0 {
                    self.deallocations += 1;
                }
                match info.kind {
                    yom_types::CollectionKind::List => {
                        for element in elements.into_iter().rev() {
                            self.drop_value(element)?;
                        }
                    }
                    yom_types::CollectionKind::Map | yom_types::CollectionKind::Set => {
                        for index in (0..states.len()).rev() {
                            if states[index] != 1 {
                                continue;
                            }
                            if let Some(Some(value)) = values.get(index).cloned() {
                                self.drop_value(value)?;
                            }
                            if let Some(Some(key)) = keys.get(index).cloned() {
                                self.drop_value(key)?;
                            }
                        }
                    }
                }
                Ok(())
            }
            Value::Child(id) => {
                if self.heap.remove(&id).is_none() {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid child handle {id}"
                    )));
                }
                self.deallocations += 1;
                let Some(child) = self.children.remove(&id) else {
                    return Err(RunError::Internal(format!(
                        "invalid child handle {id}: owner state missing"
                    )));
                };
                // The two chunk headers plus one capacity per
                // nonempty latest chunk: exactly the storage
                // `allocate_child` and pump replacements counted,
                // freed here just like `yom_child_drop`.
                self.deallocations += 2
                    + u64::from(!child.stdout_chunk().is_empty())
                    + u64::from(!child.stderr_chunk().is_empty());
                // Dropping the owner runs its infallible
                // best-effort cleanup (close ends, kill a live
                // direct child, wait if unreaped, never twice);
                // after finalization it only frees local storage.
                drop(child);
                Ok(())
            }
        }
    }

    #[cfg(test)]
    fn record_drop_trace(&mut self, value: &Value) {
        let id = match value {
            Value::String(id)
            | Value::Buffer(id)
            | Value::Collection(id)
            | Value::Arguments(id)
            | Value::ProcessOutput(id)
            | Value::Child(id)
            | Value::Json(id) => Some(*id),
            Value::Struct { id, .. } | Value::Enum { id, .. } | Value::Array { id, .. } => {
                Some(*id)
            }
            Value::Bool(_)
            | Value::Int(_)
            | Value::Uint(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Uninit => None,
        };
        if let Some(id) = id {
            self.drop_trace.push(id);
        }
    }

    fn read_int_local(
        &self,
        locals: &[Option<Value>],
        local: crate::ir::LocalId,
    ) -> Result<i64, RunError> {
        match locals.get(local.index()).and_then(|slot| slot.as_ref()) {
            Some(Value::Int(value)) => Ok(*value),
            Some(Value::Uint(value)) => i64::try_from(*value)
                .map_err(|_| RunError::Internal("loop cursor exceeds int range".to_owned())),
            _ => Err(RunError::Internal(format!(
                "loop cursor local {local} is not an initialized int"
            ))),
        }
    }

    fn write_bool_local(
        locals: &mut [Option<Value>],
        local: crate::ir::LocalId,
        value: bool,
    ) -> Result<(), RunError> {
        Self::write_local(locals, local, Value::Bool(value))
    }

    fn write_slot_local(
        &mut self,
        locals: &mut [Option<Value>],
        local: crate::ir::LocalId,
        slot: usize,
    ) -> Result<(), RunError> {
        let value = i64::try_from(slot)
            .map_err(|_| RunError::Internal("loop slot exceeds int range".to_owned()))?;
        Self::write_local(locals, local, Value::Int(value))
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_iter_next(
        &mut self,
        locals: &mut [Option<Value>],
        dest: crate::ir::LocalId,
        root: crate::ir::LocalId,
        cursor: crate::ir::LocalId,
        slot_local: crate::ir::LocalId,
        found: crate::ir::LocalId,
        source: IterSourceKind,
        mode: IterMode,
    ) -> Result<(), RunError> {
        let root_value = locals
            .get(root.index())
            .and_then(|entry| entry.clone())
            .ok_or_else(|| RunError::Internal("iteration root is uninitialized".to_owned()))?;
        let cursor_value = self.read_int_local(locals, cursor)?;
        if cursor_value < 0 {
            return Err(RunError::Internal("negative iteration cursor".to_owned()));
        }
        let cursor_index = usize::try_from(cursor_value)
            .map_err(|_| RunError::Internal("iteration cursor overflow".to_owned()))?;
        let mut value: Option<Value> = None;
        let mut slot_index: Option<usize> = None;
        let mut next_cursor = cursor_index;
        let mut drop_after: Option<Value> = None;
        match source {
            IterSourceKind::Array { length } => {
                let Value::Array {
                    id, length: actual, ..
                } = root_value
                else {
                    return Err(RunError::Internal(
                        "array iteration root is not an array".to_owned(),
                    ));
                };
                if actual != length {
                    return Err(RunError::Internal(
                        "array iteration length metadata mismatch".to_owned(),
                    ));
                }
                if cursor_index < actual
                    && let Some(HeapObject::Array { values }) = self.heap.get_mut(&id)
                {
                    let current = values.get_mut(cursor_index).ok_or_else(|| {
                        RunError::Internal("array iteration slot out of range".to_owned())
                    })?;
                    if matches!(current, Value::Uninit) {
                        return Err(RunError::Internal(
                            "read of uninitialized array element".to_owned(),
                        ));
                    }
                    value = Some(current.clone());
                    if mode == IterMode::Take {
                        *current = Value::Uninit;
                    }
                    slot_index = Some(cursor_index);
                    next_cursor = cursor_index + 1;
                } else {
                    next_cursor = actual;
                }
            }
            IterSourceKind::List => {
                let Value::Collection(id) = root_value else {
                    return Err(RunError::Internal(
                        "List iteration root is not a collection".to_owned(),
                    ));
                };
                let Some(HeapObject::Collection { info, elements, .. }) = self.heap.get_mut(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "invalid collection handle {id}"
                    )));
                };
                if info.kind != yom_types::CollectionKind::List {
                    return Err(RunError::Internal(
                        "List iteration root is not a List".to_owned(),
                    ));
                }
                if cursor_index < elements.len() {
                    let current = elements.get_mut(cursor_index).ok_or_else(|| {
                        RunError::Internal("List iteration slot out of range".to_owned())
                    })?;
                    value = Some(current.clone());
                    if mode == IterMode::Take {
                        *current = Value::Uninit;
                    }
                    slot_index = Some(cursor_index);
                    next_cursor = cursor_index + 1;
                } else {
                    next_cursor = elements.len();
                }
            }
            IterSourceKind::MapKeys | IterSourceKind::Set => {
                let Value::Collection(id) = root_value else {
                    return Err(RunError::Internal(
                        "Map/Set iteration root is not a collection".to_owned(),
                    ));
                };
                let Some(HeapObject::Collection {
                    info,
                    states,
                    keys,
                    values,
                    ..
                }) = self.heap.get_mut(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "invalid collection handle {id}"
                    )));
                };
                let expected = if source == IterSourceKind::MapKeys {
                    yom_types::CollectionKind::Map
                } else {
                    yom_types::CollectionKind::Set
                };
                if info.kind != expected {
                    return Err(RunError::Internal(
                        "Map/Set iteration root kind mismatch".to_owned(),
                    ));
                }
                let mut scan = cursor_index;
                while scan < states.len() {
                    if states[scan] == 1 {
                        slot_index = Some(scan);
                        next_cursor = scan + 1;
                        if mode == IterMode::Take {
                            states[scan] = 0;
                            value = keys[scan].take();
                            if source == IterSourceKind::MapKeys {
                                drop_after = values[scan].take();
                            }
                        } else {
                            value = keys[scan].clone();
                        }
                        break;
                    }
                    scan += 1;
                }
                if slot_index.is_none() {
                    next_cursor = states.len();
                }
            }
        }
        let has_value = value.is_some();
        if let Some(value) = value {
            Self::write_local(locals, dest, value)?;
        }
        if let Some(index) = slot_index {
            self.write_slot_local(locals, slot_local, index)?;
        }
        let next_cursor_i64 = i64::try_from(next_cursor)
            .map_err(|_| RunError::Internal("iteration cursor overflow".to_owned()))?;
        Self::write_local(locals, cursor, Value::Int(next_cursor_i64))?;
        Self::write_bool_local(locals, found, has_value)?;
        if let Some(value) = drop_after {
            self.drop_value(value)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_iter_write_back(
        &mut self,
        locals: &[Option<Value>],
        value: crate::ir::LocalId,
        root: crate::ir::LocalId,
        slot: crate::ir::LocalId,
        source: IterSourceKind,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        let root_value = locals
            .get(root.index())
            .and_then(|entry| entry.clone())
            .ok_or_else(|| RunError::Internal("writeback root is uninitialized".to_owned()))?;
        let slot_value = self.read_int_local(locals, slot)?;
        if slot_value < 0 {
            return Err(RunError::Internal("negative writeback slot".to_owned()));
        }
        let slot_index = usize::try_from(slot_value)
            .map_err(|_| RunError::Internal("writeback slot overflow".to_owned()))?;
        let new_value = locals
            .get(value.index())
            .and_then(|entry| entry.clone())
            .ok_or_else(|| RunError::Internal("writeback binding is uninitialized".to_owned()))?;
        let old = match source {
            IterSourceKind::Array { length } => {
                let Value::Array {
                    id, length: actual, ..
                } = root_value
                else {
                    return Err(RunError::Internal(
                        "array writeback root is not an array".to_owned(),
                    ));
                };
                if actual != length {
                    return Err(RunError::Internal(
                        "array writeback length metadata mismatch".to_owned(),
                    ));
                }
                let Some(HeapObject::Array { values }) = self.heap.get_mut(&id) else {
                    return Err(RunError::Internal(format!("invalid array handle {id}")));
                };
                let entry = values.get_mut(slot_index).ok_or_else(|| {
                    RunError::Internal("array writeback slot out of range".to_owned())
                })?;
                let old = entry.clone();
                if matches!(old, Value::Uninit) {
                    return Err(RunError::Internal(
                        "writeback into uninitialized slot".to_owned(),
                    ));
                }
                if let Some(old_handle) = Self::slot_handle_id(&old)
                    && Self::slot_handle_id(&new_value) == Some(old_handle)
                {
                    return Ok(());
                }
                *entry = new_value;
                old
            }
            IterSourceKind::List => {
                let Value::Collection(id) = root_value else {
                    return Err(RunError::Internal(
                        "List writeback root is not a collection".to_owned(),
                    ));
                };
                let Some(HeapObject::Collection { info, elements, .. }) = self.heap.get_mut(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "invalid collection handle {id}"
                    )));
                };
                if info.kind != yom_types::CollectionKind::List {
                    return Err(RunError::Internal(
                        "List writeback root is not a List".to_owned(),
                    ));
                }
                let entry = elements.get_mut(slot_index).ok_or_else(|| {
                    RunError::Internal("List writeback slot out of range".to_owned())
                })?;
                let old = entry.clone();
                if matches!(old, Value::Uninit) {
                    return Err(RunError::Internal(
                        "writeback into uninitialized slot".to_owned(),
                    ));
                }
                if let Some(old_handle) = Self::slot_handle_id(&old)
                    && Self::slot_handle_id(&new_value) == Some(old_handle)
                {
                    return Ok(());
                }
                *entry = new_value;
                old
            }
            IterSourceKind::MapKeys | IterSourceKind::Set => {
                return Err(self.trap(TrapKind::Unreachable, span));
            }
        };
        if Self::slot_handle_id(&old).is_some() {
            self.drop_value(old)?;
        }
        Ok(())
    }

    fn slot_handle_id(value: &Value) -> Option<(u8, u64)> {
        match value {
            Value::String(id) => Some((1, *id)),
            Value::Buffer(id) => Some((2, *id)),
            Value::Struct { id, .. } => Some((3, *id)),
            Value::Enum { id, .. } => Some((4, *id)),
            Value::Array { id, .. } => Some((5, *id)),
            Value::Collection(id) => Some((6, *id)),
            Value::Arguments(id) => Some((7, *id)),
            Value::ProcessOutput(id) => Some((8, *id)),
            Value::Child(id) => Some((9, *id)),
            Value::Json(id) => Some((10, *id)),
            Value::Bool(_)
            | Value::Int(_)
            | Value::Uint(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Uninit => None,
        }
    }
    fn collection_info_for_type(&self, ty: Type) -> Result<CollectionInfo, RunError> {
        let Type::Struct(symbol) = ty else {
            return Err(RunError::Internal(format!(
                "`{ty}` is not a collection type"
            )));
        };
        self.module
            .structs
            .iter()
            .find(|structure| structure.symbol == symbol)
            .and_then(|structure| structure.collection.clone())
            .ok_or_else(|| {
                RunError::Internal(format!("missing collection metadata for symbol {symbol}"))
            })
    }

    fn option_shell_for(&self, payload: Type) -> Result<(SymbolId, usize, usize), RunError> {
        for enumeration in &self.module.enums {
            let Some(some_index) = enumeration
                .variants
                .iter()
                .position(|variant| variant.name == "Some")
            else {
                continue;
            };
            let Some(none_index) = enumeration
                .variants
                .iter()
                .position(|variant| variant.name == "None")
            else {
                continue;
            };
            let some = &enumeration.variants[some_index];
            if some.payload.len() == 1
                && some.payload[0].ty == payload
                && enumeration.variants[none_index].payload.is_empty()
                && enumeration.name.starts_with("Option[")
                && enumeration.name.ends_with(']')
                && !enumeration.name.starts_with("user.")
            {
                return Ok((enumeration.symbol, none_index, some_index));
            }
        }
        Err(RunError::Internal(format!(
            "missing Option[{payload}] metadata"
        )))
    }

    fn make_option_value(&mut self, payload: Type, some: Option<Value>) -> Result<Value, RunError> {
        let (symbol, none_index, some_index) = self.option_shell_for(payload)?;
        let (variant_index, fields) = match some {
            Some(value) => (some_index, vec![value]),
            None => (none_index, Vec::new()),
        };
        let id = self.allocate(HeapObject::Enum {
            variant_index,
            fields,
        });
        Ok(Value::Enum { id, ty: symbol })
    }

    fn call_collection_callback(
        &mut self,
        symbol: SymbolId,
        args: Vec<Value>,
    ) -> Result<Value, RunError> {
        let module = self.module;
        let Some(callee) = module
            .functions
            .iter()
            .find(|function| function.symbol == Some(symbol))
        else {
            return Err(RunError::Internal(format!(
                "collection callback function symbol {symbol} is missing"
            )));
        };
        let (result, _) = self.exec_function(callee, args)?;
        result.ok_or_else(|| {
            RunError::Internal(format!(
                "collection callback symbol {symbol} returned no value"
            ))
        })
    }

    fn collection_hash_value(
        &mut self,
        symbol: Option<SymbolId>,
        key: &Value,
        op_name: &str,
    ) -> Result<i64, RunError> {
        let Some(symbol) = symbol else {
            return Err(RunError::Internal(format!(
                "`{op_name}` has no resolved hash method"
            )));
        };
        match self.call_collection_callback(symbol, vec![key.clone()])? {
            Value::Int(value) => Ok(value),
            _ => Err(RunError::Internal(format!(
                "`{op_name}` hash method did not return int"
            ))),
        }
    }

    fn collection_equals_values(
        &mut self,
        symbol: Option<SymbolId>,
        left: &Value,
        right: &Value,
        op_name: &str,
    ) -> Result<bool, RunError> {
        let Some(symbol) = symbol else {
            return Err(RunError::Internal(format!(
                "`{op_name}` has no resolved equals method"
            )));
        };
        match self.call_collection_callback(symbol, vec![left.clone(), right.clone()])? {
            Value::Bool(value) => Ok(value),
            _ => Err(RunError::Internal(format!(
                "`{op_name}` equals method did not return bool"
            ))),
        }
    }

    fn grow_collection_table(
        &mut self,
        id: u64,
        key_ty: Type,
        value_ty: Option<Type>,
        hash: Option<SymbolId>,
        op_name: &str,
    ) -> Result<(), RunError> {
        let (old_cap, old_states, old_keys, old_values) = match self.heap.get(&id) {
            Some(HeapObject::Collection {
                info,
                capacity,
                states,
                keys,
                values,
                ..
            }) if info.kind != yom_types::CollectionKind::List => {
                (*capacity, states.clone(), keys.clone(), values.clone())
            }
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid collection handle {id}"
                )));
            }
        };
        let new_cap = if old_cap == 0 { 8 } else { old_cap * 2 };
        let mut new_states = vec![0u8; new_cap];
        let mut new_keys = vec![None; new_cap];
        let mut new_values = vec![None; new_cap];
        let mask = new_cap - 1;
        for index in 0..old_cap {
            if old_states[index] != 1 {
                continue;
            }
            let Some(key) = old_keys[index].clone() else {
                return Err(RunError::Internal("missing collection key".to_owned()));
            };
            let hash_value = self.collection_hash_value(hash, &key, op_name)?;
            let mut slot = (hash_value as u64 as usize) & mask;
            while new_states[slot] != 0 {
                slot = (slot + 1) & mask;
            }
            new_states[slot] = 1;
            new_keys[slot] = Some(key);
            if value_ty.is_some() {
                new_values[slot] = old_values[index].clone();
            }
        }
        self.allocations += 1;
        if old_cap > 0 {
            self.deallocations += 1;
        }
        match self.heap.get_mut(&id) {
            Some(HeapObject::Collection {
                capacity,
                states,
                keys,
                values,
                ..
            }) => {
                *capacity = new_cap;
                *states = new_states;
                *keys = new_keys;
                *values = new_values;
            }
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid collection handle {id}"
                )));
            }
        }
        let _ = key_ty;
        Ok(())
    }

    fn collection_find_slot(
        &mut self,
        id: u64,
        key: &Value,
        hash: Option<SymbolId>,
        equals: Option<SymbolId>,
        op_name: &str,
    ) -> Result<(bool, usize, usize), RunError> {
        let (cap, states, keys) = match self.heap.get(&id) {
            Some(HeapObject::Collection {
                info,
                capacity,
                states,
                keys,
                ..
            }) if info.kind != yom_types::CollectionKind::List => {
                (*capacity, states.clone(), keys.clone())
            }
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid collection handle {id}"
                )));
            }
        };
        if cap == 0 {
            return Ok((false, usize::MAX, usize::MAX));
        }
        let hash_value = self.collection_hash_value(hash, key, op_name)?;
        let mask = cap - 1;
        let mut slot = (hash_value as u64 as usize) & mask;
        let mut first_deleted = usize::MAX;
        for _ in 0..cap {
            match states[slot] {
                0 => {
                    return Ok((
                        false,
                        usize::MAX,
                        if first_deleted != usize::MAX {
                            first_deleted
                        } else {
                            slot
                        },
                    ));
                }
                2 => {
                    if first_deleted == usize::MAX {
                        first_deleted = slot;
                    }
                }
                _ => {
                    if let Some(stored) = keys.get(slot).and_then(Option::as_ref)
                        && self.collection_equals_values(equals, stored, key, op_name)?
                    {
                        return Ok((true, slot, slot));
                    }
                }
            }
            slot = (slot + 1) & mask;
        }
        Ok((false, usize::MAX, first_deleted))
    }

    fn collection_table_used_and_cap(&self, id: u64) -> Result<(usize, usize), RunError> {
        match self.heap.get(&id) {
            Some(HeapObject::Collection {
                info,
                capacity,
                states,
                ..
            }) if info.kind != yom_types::CollectionKind::List => Ok((
                states.iter().filter(|state| **state != 0).count(),
                *capacity,
            )),
            _ => Err(RunError::Internal(format!(
                "invalid collection handle {id}"
            ))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_collection_call(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        op: CollectionOp,
        hash: Option<SymbolId>,
        equals: Option<SymbolId>,
        copy_a: bool,
        copy_b: bool,
        args: &[crate::ir::Operand],
        values: &[Value],
        span: SourceSpan,
    ) -> Result<(), RunError> {
        let collection_ty = if op == CollectionOp::New {
            let Some(dest) = dest else {
                return Err(RunError::Internal(
                    "collection constructor has no destination".to_owned(),
                ));
            };
            function
                .locals
                .get(dest.index())
                .map(|local| local.ty)
                .ok_or_else(|| {
                    RunError::Internal(format!(
                        "collection constructor destination {dest} is undefined"
                    ))
                })?
        } else {
            let Some(crate::ir::Operand::Local(local)) = args.first() else {
                return Err(RunError::Internal(
                    "collection operation has no local receiver".to_owned(),
                ));
            };
            function
                .locals
                .get(local.index())
                .map(|local| local.ty)
                .ok_or_else(|| {
                    RunError::Internal(format!("collection receiver {local} is undefined"))
                })?
        };
        let info = self.collection_info_for_type(collection_ty)?;
        match op {
            CollectionOp::New => {
                let id = self.allocate(HeapObject::Collection {
                    info,
                    elements: Vec::new(),
                    capacity: 0,
                    states: Vec::new(),
                    keys: Vec::new(),
                    values: Vec::new(),
                });
                let dest = dest.expect("checked");
                Self::write_local(locals, dest, Value::Collection(id))?;
            }
            CollectionOp::Len | CollectionOp::IsEmpty => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal(
                        "collection length needs a collection".to_owned(),
                    ));
                };
                let len = match self.heap.get(&id) {
                    Some(HeapObject::Collection {
                        info,
                        elements,
                        keys,
                        ..
                    }) => match info.kind {
                        yom_types::CollectionKind::List => elements.len(),
                        yom_types::CollectionKind::Map | yom_types::CollectionKind::Set => {
                            keys.iter().filter(|slot| slot.is_some()).count()
                        }
                    },
                    _ => {
                        return Err(RunError::Internal(format!(
                            "invalid collection handle {id}"
                        )));
                    }
                };
                if let Some(dest) = dest {
                    if op == CollectionOp::Len {
                        Self::write_local(locals, dest, Value::Int(len as i64))?;
                    } else {
                        Self::write_local(locals, dest, Value::Bool(len == 0))?;
                    }
                }
            }
            CollectionOp::ListPush => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.push needs a List".to_owned()));
                };
                let raw_value = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("List.push needs a value".to_owned()))?;
                let value = if copy_a {
                    self.clone_value(&raw_value)?
                } else {
                    raw_value
                };
                let (needs_growth, capacity) = match self.heap.get(&id) {
                    Some(HeapObject::Collection {
                        elements, capacity, ..
                    }) => (elements.len() == *capacity, *capacity),
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                if needs_growth {
                    let next = if capacity == 0 {
                        4
                    } else {
                        capacity
                            .checked_mul(2)
                            .ok_or_else(|| self.trap(TrapKind::AllocationFailed, span))?
                    };
                    self.allocations += 1;
                    if capacity > 0 {
                        self.deallocations += 1;
                    }
                    if let Some(HeapObject::Collection { capacity, .. }) = self.heap.get_mut(&id) {
                        *capacity = next;
                    }
                }
                let Some(HeapObject::Collection { elements, .. }) = self.heap.get_mut(&id) else {
                    return Err(RunError::Internal(format!("invalid List handle {id}")));
                };
                elements.push(value);
            }
            CollectionOp::ListPop => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.pop needs a List".to_owned()));
                };
                let element = match self.heap.get_mut(&id) {
                    Some(HeapObject::Collection { info, elements, .. })
                        if info.kind == yom_types::CollectionKind::List =>
                    {
                        elements.pop()
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                let Some(dest) = dest else {
                    return Err(RunError::Internal(
                        "List.pop requires a destination".to_owned(),
                    ));
                };
                let payload = info.element().ok_or_else(|| {
                    RunError::Internal("List metadata has no element type".to_owned())
                })?;
                let option = self.make_option_value(payload, element)?;
                Self::write_local(locals, dest, option)?;
            }
            CollectionOp::ListRemoveAt => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.remove_at needs a List".to_owned()));
                };
                let index = Self::index_value(values.get(1).cloned().ok_or_else(|| {
                    RunError::Internal("List.remove_at needs an index".to_owned())
                })?)?;
                let element = match self.heap.get_mut(&id) {
                    Some(HeapObject::Collection { info, elements, .. })
                        if info.kind == yom_types::CollectionKind::List =>
                    {
                        if index < 0 || index as usize >= elements.len() {
                            None
                        } else {
                            Some(elements.remove(index as usize))
                        }
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                let Some(dest) = dest else {
                    return Err(RunError::Internal(
                        "List.remove_at requires a destination".to_owned(),
                    ));
                };
                let payload = info.element().ok_or_else(|| {
                    RunError::Internal("List metadata has no element type".to_owned())
                })?;
                let option = self.make_option_value(payload, element)?;
                Self::write_local(locals, dest, option)?;
            }
            CollectionOp::ListInsert => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.insert needs a List".to_owned()));
                };
                let index =
                    Self::index_value(values.get(1).cloned().ok_or_else(|| {
                        RunError::Internal("List.insert needs an index".to_owned())
                    })?)?;
                let raw_value = values
                    .get(2)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("List.insert needs a value".to_owned()))?;
                let (length, capacity) = match self.heap.get(&id) {
                    Some(HeapObject::Collection {
                        elements, capacity, ..
                    }) => (elements.len(), *capacity),
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                if index < 0 || index as usize > length {
                    if !copy_a {
                        self.drop_value(raw_value)?;
                    }
                    if let Some(dest) = dest {
                        Self::write_local(locals, dest, Value::Bool(false))?;
                    }
                    return Ok(());
                }
                let value = if copy_a {
                    self.clone_value(&raw_value)?
                } else {
                    raw_value
                };
                if length == capacity {
                    let next = if capacity == 0 {
                        4
                    } else {
                        capacity
                            .checked_mul(2)
                            .ok_or_else(|| self.trap(TrapKind::AllocationFailed, span))?
                    };
                    self.allocations += 1;
                    if capacity > 0 {
                        self.deallocations += 1;
                    }
                    if let Some(HeapObject::Collection { capacity, .. }) = self.heap.get_mut(&id) {
                        *capacity = next;
                    }
                }
                let Some(HeapObject::Collection { elements, .. }) = self.heap.get_mut(&id) else {
                    return Err(RunError::Internal(format!("invalid List handle {id}")));
                };
                elements.insert(index as usize, value);
                if let Some(dest) = dest {
                    Self::write_local(locals, dest, Value::Bool(true))?;
                }
            }
            CollectionOp::ListGetCopy => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.get_copy needs a List".to_owned()));
                };
                let index = Self::index_value(values.get(1).cloned().ok_or_else(|| {
                    RunError::Internal("List.get_copy needs an index".to_owned())
                })?)?;
                let element = match self.heap.get(&id) {
                    Some(HeapObject::Collection { info, elements, .. })
                        if info.kind == yom_types::CollectionKind::List =>
                    {
                        if index < 0 || index as usize >= elements.len() {
                            None
                        } else {
                            Some(elements[index as usize].clone())
                        }
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                let Some(dest) = dest else {
                    return Err(RunError::Internal(
                        "List.get_copy requires a destination".to_owned(),
                    ));
                };
                let payload = info.element().ok_or_else(|| {
                    RunError::Internal("List metadata has no element type".to_owned())
                })?;
                let option = match element {
                    Some(element) => {
                        let copied = self.clone_value(&element)?;
                        self.make_option_value(payload, Some(copied))?
                    }
                    None => self.make_option_value(payload, None)?,
                };
                Self::write_local(locals, dest, option)?;
            }
            CollectionOp::ListSetCopy => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.set_copy needs a List".to_owned()));
                };
                let index = Self::index_value(values.get(1).cloned().ok_or_else(|| {
                    RunError::Internal("List.set_copy needs an index".to_owned())
                })?)?;
                let input = values
                    .get(2)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("List.set_copy needs a value".to_owned()))?;
                let existing = match self.heap.get(&id) {
                    Some(HeapObject::Collection { info, elements, .. })
                        if info.kind == yom_types::CollectionKind::List =>
                    {
                        if index < 0 || index as usize >= elements.len() {
                            None
                        } else {
                            Some(elements[index as usize].clone())
                        }
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                let replaced = if let Some(old) = existing {
                    let copied = self.clone_value(&input)?;
                    if let Some(HeapObject::Collection { elements, .. }) = self.heap.get_mut(&id) {
                        elements[index as usize] = copied;
                    }
                    self.drop_value(old)?;
                    true
                } else {
                    false
                };
                if let Some(dest) = dest {
                    Self::write_local(locals, dest, Value::Bool(replaced))?;
                }
            }
            CollectionOp::ListContains => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("List.contains needs a List".to_owned()));
                };
                let lookup = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("List.contains needs a value".to_owned()))?;
                let Some(symbol) = equals else {
                    return Err(RunError::Internal(
                        "List.contains has no equals method".to_owned(),
                    ));
                };
                let elements = match self.heap.get(&id) {
                    Some(HeapObject::Collection { info, elements, .. })
                        if info.kind == yom_types::CollectionKind::List =>
                    {
                        elements.clone()
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid List handle {id}")));
                    }
                };
                let mut found = false;
                for element in elements {
                    let result =
                        self.call_collection_callback(symbol, vec![element, lookup.clone()])?;
                    if matches!(result, Value::Bool(true)) {
                        found = true;
                        break;
                    }
                }
                if let Some(dest) = dest {
                    Self::write_local(locals, dest, Value::Bool(found))?;
                }
            }
            CollectionOp::Clear => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal(
                        "collection clear needs a collection".to_owned(),
                    ));
                };
                let drained = match self.heap.get_mut(&id) {
                    Some(HeapObject::Collection {
                        info,
                        elements,
                        capacity,
                        states,
                        keys,
                        values,
                        ..
                    }) => match info.kind {
                        yom_types::CollectionKind::List => {
                            // Clear drops in reverse storage order, matching
                            // List drop and the native runtime's clear path.
                            let mut drained = std::mem::take(elements);
                            drained.reverse();
                            drained
                        }
                        yom_types::CollectionKind::Map | yom_types::CollectionKind::Set => {
                            let mut drained = Vec::new();
                            for index in (0..*capacity).rev() {
                                if states[index] != 1 {
                                    continue;
                                }
                                if info.kind == yom_types::CollectionKind::Map
                                    && let Some(value) = values[index].take()
                                {
                                    drained.push(value);
                                }
                                if let Some(key) = keys[index].take() {
                                    drained.push(key);
                                }
                            }
                            for state in states.iter_mut() {
                                *state = 0;
                            }
                            drained
                        }
                    },
                    _ => {
                        return Err(RunError::Internal(format!(
                            "invalid collection handle {id}"
                        )));
                    }
                };
                for value in drained {
                    self.drop_value(value)?;
                }
            }
            CollectionOp::MapInsert => {
                let key_ty = info
                    .key()
                    .ok_or_else(|| RunError::Internal("Map metadata has no key type".to_owned()))?;
                let value_ty = info.value().ok_or_else(|| {
                    RunError::Internal("Map metadata has no value type".to_owned())
                })?;
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Map.insert needs a Map".to_owned()));
                };
                let key_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Map.insert needs a key".to_owned()))?;
                let value_in = values
                    .get(2)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Map.insert needs a value".to_owned()))?;
                let (used, cap) = self.collection_table_used_and_cap(id)?;
                if cap == 0 || used >= cap - cap / 4 {
                    self.grow_collection_table(id, key_ty, Some(value_ty), hash, "Map.insert")?;
                }
                let (exists, found, insert) =
                    self.collection_find_slot(id, &key_in, hash, equals, "Map.insert")?;
                let old = if exists && found != usize::MAX {
                    let old_value = match self.heap.get_mut(&id) {
                        Some(HeapObject::Collection { values, .. }) => values[found].take(),
                        _ => None,
                    };
                    let stored_value = if copy_b {
                        self.clone_value(&value_in)?
                    } else {
                        value_in
                    };
                    if let Some(HeapObject::Collection { values, .. }) = self.heap.get_mut(&id) {
                        values[found] = Some(stored_value);
                    }
                    if !copy_a {
                        self.drop_value(key_in)?;
                    }
                    old_value
                } else {
                    if insert == usize::MAX {
                        return Err(RunError::Internal(
                            "Map.insert found no insertion slot".to_owned(),
                        ));
                    }
                    let stored_key = if copy_a {
                        self.clone_value(&key_in)?
                    } else {
                        key_in
                    };
                    let stored_value = if copy_b {
                        self.clone_value(&value_in)?
                    } else {
                        value_in
                    };
                    if let Some(HeapObject::Collection {
                        states,
                        keys,
                        values,
                        ..
                    }) = self.heap.get_mut(&id)
                    {
                        states[insert] = 1;
                        keys[insert] = Some(stored_key);
                        values[insert] = Some(stored_value);
                    }
                    None
                };
                if let Some(dest) = dest {
                    let option = self.make_option_value(value_ty, old)?;
                    Self::write_local(locals, dest, option)?;
                }
            }
            CollectionOp::MapRemove => {
                let value_ty = info.value().ok_or_else(|| {
                    RunError::Internal("Map metadata has no value type".to_owned())
                })?;
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Map.remove needs a Map".to_owned()));
                };
                let key_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Map.remove needs a key".to_owned()))?;
                let (exists, found, _) =
                    self.collection_find_slot(id, &key_in, hash, equals, "Map.remove")?;
                let mut removed = None;
                if exists && found != usize::MAX {
                    let old_pair = match self.heap.get_mut(&id) {
                        Some(HeapObject::Collection {
                            states,
                            keys,
                            values,
                            ..
                        }) => {
                            states[found] = 2;
                            let old_key = keys[found].take();
                            let old_value = values[found].take();
                            (old_key, old_value)
                        }
                        _ => (None, None),
                    };
                    if let Some(old_key) = old_pair.0 {
                        self.drop_value(old_key)?;
                    }
                    removed = old_pair.1;
                }
                if !copy_a {
                    self.drop_value(key_in)?;
                }
                if let Some(dest) = dest {
                    let option = self.make_option_value(value_ty, removed)?;
                    Self::write_local(locals, dest, option)?;
                }
            }
            CollectionOp::MapContainsKey => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal(
                        "Map.contains_key needs a Map".to_owned(),
                    ));
                };
                let key_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Map.contains_key needs a key".to_owned()))?;
                let (exists, _, _) =
                    self.collection_find_slot(id, &key_in, hash, equals, "Map.contains_key")?;
                if let Some(dest) = dest {
                    Self::write_local(locals, dest, Value::Bool(exists))?;
                }
            }
            CollectionOp::MapGetCopy => {
                let value_ty = info.value().ok_or_else(|| {
                    RunError::Internal("Map metadata has no value type".to_owned())
                })?;
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Map.get_copy needs a Map".to_owned()));
                };
                let key_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Map.get_copy needs a key".to_owned()))?;
                let (exists, found, _) =
                    self.collection_find_slot(id, &key_in, hash, equals, "Map.get_copy")?;
                let value = if exists && found != usize::MAX {
                    let stored = match self.heap.get(&id) {
                        Some(HeapObject::Collection { values, .. }) => values[found].clone(),
                        _ => None,
                    };
                    match stored {
                        Some(value) => Some(self.clone_value(&value)?),
                        None => None,
                    }
                } else {
                    None
                };
                if let Some(dest) = dest {
                    let option = self.make_option_value(value_ty, value)?;
                    Self::write_local(locals, dest, option)?;
                }
            }
            CollectionOp::SetInsert => {
                let element_ty = info.element().ok_or_else(|| {
                    RunError::Internal("Set metadata has no element type".to_owned())
                })?;
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Set.insert needs a Set".to_owned()));
                };
                let value_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Set.insert needs a value".to_owned()))?;
                let (used, cap) = self.collection_table_used_and_cap(id)?;
                if cap == 0 || used >= cap - cap / 4 {
                    self.grow_collection_table(id, element_ty, None, hash, "Set.insert")?;
                }
                let (exists, _, insert) =
                    self.collection_find_slot(id, &value_in, hash, equals, "Set.insert")?;
                if exists {
                    if !copy_a {
                        self.drop_value(value_in)?;
                    }
                    if let Some(dest) = dest {
                        Self::write_local(locals, dest, Value::Bool(false))?;
                    }
                } else {
                    if insert == usize::MAX {
                        return Err(RunError::Internal(
                            "Set.insert found no insertion slot".to_owned(),
                        ));
                    }
                    let stored = if copy_a {
                        self.clone_value(&value_in)?
                    } else {
                        value_in
                    };
                    if let Some(HeapObject::Collection { states, keys, .. }) =
                        self.heap.get_mut(&id)
                    {
                        states[insert] = 1;
                        keys[insert] = Some(stored);
                    }
                    if let Some(dest) = dest {
                        Self::write_local(locals, dest, Value::Bool(true))?;
                    }
                }
            }
            CollectionOp::SetRemove => {
                let element_ty = info.element().ok_or_else(|| {
                    RunError::Internal("Set metadata has no element type".to_owned())
                })?;
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Set.remove needs a Set".to_owned()));
                };
                let value_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Set.remove needs a value".to_owned()))?;
                let (exists, found, _) =
                    self.collection_find_slot(id, &value_in, hash, equals, "Set.remove")?;
                let mut removed = None;
                if exists && found != usize::MAX {
                    removed = match self.heap.get_mut(&id) {
                        Some(HeapObject::Collection { states, keys, .. }) => {
                            states[found] = 2;
                            keys[found].take()
                        }
                        _ => None,
                    };
                }
                if !copy_a {
                    self.drop_value(value_in)?;
                }
                if let Some(dest) = dest {
                    let option = self.make_option_value(element_ty, removed)?;
                    Self::write_local(locals, dest, option)?;
                }
            }
            CollectionOp::SetContains => {
                let Some(Value::Collection(id)) = values.first().cloned() else {
                    return Err(RunError::Internal("Set.contains needs a Set".to_owned()));
                };
                let value_in = values
                    .get(1)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("Set.contains needs a value".to_owned()))?;
                let (exists, _, _) =
                    self.collection_find_slot(id, &value_in, hash, equals, "Set.contains")?;
                if let Some(dest) = dest {
                    Self::write_local(locals, dest, Value::Bool(exists))?;
                }
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), RunError> {
        if self.steps >= self.step_limit {
            return Err(RunError::StepLimit);
        }
        self.steps += 1;
        Ok(())
    }

    /// Executes a function, returning its result value together with
    /// the final value of every parameter local (in `params` order) so
    /// callers can copy `mut` parameters back on normal return.
    fn exec_function(
        &mut self,
        function: &MirFunction,
        args: Vec<Value>,
    ) -> Result<(Option<Value>, Vec<Option<Value>>), RunError> {
        if args.len() != function.params.len() {
            return Err(RunError::Internal(format!(
                "argument count mismatch calling `{}`",
                function.name
            )));
        }
        self.call_depth += 1;
        if self.call_depth > self.recursion_limit {
            self.call_depth -= 1;
            return Err(RunError::RecursionLimit);
        }
        let result = self.exec_function_inner(function, args);
        self.call_depth -= 1;
        result
    }

    fn exec_function_inner(
        &mut self,
        function: &MirFunction,
        args: Vec<Value>,
    ) -> Result<(Option<Value>, Vec<Option<Value>>), RunError> {
        let mut locals: Vec<Option<Value>> = vec![None; function.locals.len()];
        for (param, arg) in function.params.iter().zip(args) {
            match locals.get_mut(param.index()) {
                Some(slot) => *slot = Some(arg),
                None => {
                    return Err(RunError::Internal(format!(
                        "parameter {param} is out of range for `{}`",
                        function.name
                    )));
                }
            }
        }
        let mut current_block = 0usize;
        loop {
            let Some(block) = function.blocks.get(current_block) else {
                return Err(RunError::Internal(format!(
                    "block index {current_block} is out of range in `{}`",
                    function.name
                )));
            };
            for instruction in &block.instructions {
                self.tick()?;
                self.exec_instruction(function, &mut locals, instruction)?;
            }
            self.tick()?;
            match &block.terminator.kind {
                crate::ir::TerminatorKind::Goto { target } => {
                    current_block = target.index();
                }
                crate::ir::TerminatorKind::Branch {
                    condition,
                    then_block,
                    else_block,
                } => {
                    let value = self.read_operand(&locals, condition)?;
                    let Value::Bool(flag) = value else {
                        return Err(RunError::Internal(
                            "branch condition evaluated to a non-bool value".to_owned(),
                        ));
                    };
                    current_block = if flag {
                        then_block.index()
                    } else {
                        else_block.index()
                    };
                }
                crate::ir::TerminatorKind::EnumDispatch {
                    object,
                    enum_symbol,
                    edges,
                } => {
                    let value = self.read_operand(&locals, object)?;
                    let Value::Enum { id, ty } = value else {
                        return Err(RunError::Internal(
                            "enum dispatch object is not an enum handle".to_owned(),
                        ));
                    };
                    if ty != *enum_symbol {
                        return Err(RunError::Internal(
                            "enum dispatch enum type mismatch".to_owned(),
                        ));
                    }
                    let Some(HeapObject::Enum { variant_index, .. }) = self.heap.get(&id) else {
                        return Err(RunError::Internal(format!("invalid enum handle {id}")));
                    };
                    let edge = edges
                        .iter()
                        .find(|edge| edge.variant_index == *variant_index)
                        .ok_or_else(|| {
                            RunError::Internal(
                                "enum dispatch tag has no matching variant edge".to_owned(),
                            )
                        })?;
                    current_block = edge.target.index();
                }
                crate::ir::TerminatorKind::Return { value } => {
                    let result = match value {
                        Some(operand) => Some(self.read_operand(&locals, operand)?),
                        None => None,
                    };
                    let final_params: Vec<Option<Value>> = function
                        .params
                        .iter()
                        .map(|param| locals.get(param.index()).cloned().flatten())
                        .collect();
                    return Ok((result, final_params));
                }
                crate::ir::TerminatorKind::ContractTrap {
                    kind,
                    left,
                    right,
                    operand_ty,
                    inputs,
                } => {
                    // P3.33: capture structured detail from the
                    // preserved scalar operands when this run opted
                    // in, then trap exactly as the corresponding
                    // ordinary contract failure. Unavailable data
                    // falls back to the original trap with no detail.
                    if self.detail_mode.is_enabled() {
                        let detail = self.build_contract_detail(
                            function,
                            &locals,
                            *kind,
                            left,
                            right,
                            *operand_ty,
                            inputs,
                            block.terminator.span,
                        );
                        self.contract_detail = detail;
                    }
                    return Err(RunError::Trap {
                        kind: *kind,
                        span: Some(block.terminator.span),
                    });
                }
                crate::ir::TerminatorKind::Trap { kind } => {
                    return Err(RunError::Trap {
                        kind: *kind,
                        span: Some(block.terminator.span),
                    });
                }
            }
        }
    }

    /// Builds the structured detail for one `ContractTrap` from its
    /// preserved scalar operands (ADR-025, P3.33), or `None` when
    /// any operand is unavailable or not an integer scalar — the
    /// caller then falls back to the original trap diagnostic with
    /// no detail. Nothing is re-evaluated and no owner is reread:
    /// every value comes from the operand locals/constants the
    /// terminator itself carries.
    #[allow(clippy::too_many_arguments)]
    fn build_contract_detail(
        &self,
        function: &MirFunction,
        locals: &[Option<Value>],
        kind: TrapKind,
        left: &Operand,
        right: &Operand,
        operand_ty: Type,
        inputs: &[ContractTrapInput],
        span: SourceSpan,
    ) -> Option<ContractDetail> {
        let detail_kind = match kind {
            TrapKind::PreconditionFailed => ContractDetailKind::Precondition,
            TrapKind::PostconditionFailed => ContractDetailKind::Postcondition,
            _ => return None,
        };
        let format_operand = |operand: &Operand, ty: Type| -> Option<String> {
            let primitive = ty.as_primitive().filter(|p| p.is_integer())?;
            let value = self.read_operand(locals, operand).ok()?;
            format_integer_detail(&value, primitive)
        };
        let mut detail_inputs = Vec::with_capacity(inputs.len());
        for input in inputs {
            detail_inputs.push(ContractDetailInput {
                label: input.label.clone(),
                value: format_operand(&input.operand, input.ty)?,
            });
        }
        Some(ContractDetail {
            kind: detail_kind,
            function: function.diagnostic_name().to_owned(),
            span,
            left: format_operand(left, operand_ty)?,
            right: format_operand(right, operand_ty)?,
            inputs: detail_inputs,
        })
    }

    fn read_operand(&self, locals: &[Option<Value>], operand: &Operand) -> Result<Value, RunError> {
        match operand {
            Operand::Const(value) => Value::from_const(value),
            Operand::Local(local) => locals
                .get(local.index())
                .and_then(|slot| slot.clone())
                .ok_or_else(|| RunError::Internal(format!("read of uninitialized local {local}"))),
        }
    }

    fn write_local(
        locals: &mut [Option<Value>],
        dest: crate::ir::LocalId,
        value: Value,
    ) -> Result<(), RunError> {
        match locals.get_mut(dest.index()) {
            Some(slot) => {
                *slot = Some(value);
                Ok(())
            }
            None => Err(RunError::Internal(format!(
                "write to undefined local {dest}"
            ))),
        }
    }

    fn trap(&self, kind: TrapKind, span: SourceSpan) -> RunError {
        RunError::Trap {
            kind,
            span: Some(span),
        }
    }

    fn exec_instruction(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        instruction: &Instruction,
    ) -> Result<(), RunError> {
        // Keep the large non-recursive instruction frame off the stack
        // across Yom calls, especially on Windows debug builds.
        let InstructionKind::Call {
            dest,
            target: CallTarget::Function(symbol),
            args,
        } = &instruction.kind
        else {
            return self.exec_nonrecursive_instruction(function, locals, instruction);
        };
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.read_operand(locals, arg)?);
        }
        let module = self.module;
        let Some(callee) = module
            .functions
            .iter()
            .find(|function| function.symbol == Some(*symbol))
        else {
            return Err(RunError::Internal(format!(
                "call to unknown function symbol {symbol}"
            )));
        };
        let (result, final_params) = self.exec_function(callee, values)?;
        if let Some(dest) = dest {
            let Some(value) = result else {
                return Err(RunError::Internal(format!(
                    "void function `{}` returned no value for destination {dest}",
                    callee.name
                )));
            };
            Self::write_local(locals, *dest, value)?;
        }
        // Copy mut parameters back on normal return, like native slot pointers.
        for (index, arg) in args.iter().enumerate() {
            let is_mut = callee.params.get(index).is_some_and(|param| {
                callee
                    .locals
                    .get(param.index())
                    .is_some_and(|local| local.param_mode.is_exclusive())
            });
            if !is_mut {
                continue;
            }
            let Operand::Local(local) = arg else {
                continue;
            };
            let final_value = final_params.get(index).cloned().flatten();
            match locals.get_mut(local.index()) {
                Some(slot) => *slot = final_value,
                None => {
                    return Err(RunError::Internal(format!(
                        "mut copy-back target {local} is out of range"
                    )));
                }
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_nonrecursive_instruction(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        instruction: &Instruction,
    ) -> Result<(), RunError> {
        let span = instruction.span;
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                Self::write_local(locals, *dest, Value::from_const(value)?)?;
            }
            InstructionKind::Copy { dest, source } => {
                let value = self.read_operand(locals, source)?;
                let cloned = self.clone_value(&value)?;
                Self::write_local(locals, *dest, cloned)?;
            }
            InstructionKind::Move { dest, source } => {
                let value = locals
                    .get_mut(source.index())
                    .and_then(|slot| slot.take())
                    .ok_or_else(|| {
                        RunError::Internal(format!("move from uninitialized/moved local {source}"))
                    })?;
                Self::write_local(locals, *dest, value)?;
            }
            InstructionKind::MakeString { dest, value } => {
                let id = self.allocate(HeapObject::String(value.clone()));
                Self::write_local(locals, *dest, Value::String(id))?;
            }
            InstructionKind::Drop { local } => {
                let value = locals
                    .get_mut(local.index())
                    .and_then(|slot| slot.take())
                    .ok_or_else(|| {
                        RunError::Internal(format!("drop of uninitialized local {local}"))
                    })?;
                // ADR-021: a resource's verified destruction hook runs
                // first, borrowing the live owner through the ordinary
                // mutable-receiver call path (the same handle, no
                // additional owner and no recursive drop of `self`);
                // only then are fields released in reverse order by
                // `drop_value`. The hook identity comes from the
                // verified metadata, never from a name spelling.
                if let Value::Struct { ty, .. } = &value
                    && let Some(hook_symbol) = self
                        .module
                        .structs
                        .iter()
                        .find(|structure| structure.symbol == *ty)
                        .and_then(|structure| structure.destruction_hook)
                {
                    let module = self.module;
                    let Some(hook) = module
                        .functions
                        .iter()
                        .find(|function| function.symbol == Some(hook_symbol))
                    else {
                        return Err(RunError::Internal(format!(
                            "destruction hook symbol {hook_symbol} is absent"
                        )));
                    };
                    let _ = self.exec_function(hook, vec![value.clone()])?;
                }
                self.drop_value(value)?;
            }
            InstructionKind::StructAlloc {
                dest,
                struct_symbol,
            } => {
                let field_count = self
                    .module
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == *struct_symbol)
                    .map(|structure| structure.fields.len())
                    .ok_or_else(|| {
                        RunError::Internal(format!("unknown struct symbol {struct_symbol}"))
                    })?;
                let id = self.allocate(HeapObject::Struct {
                    fields: vec![Value::Uninit; field_count],
                });
                Self::write_local(
                    locals,
                    *dest,
                    Value::Struct {
                        id,
                        ty: *struct_symbol,
                    },
                )?;
            }
            InstructionKind::FieldLoad {
                dest,
                object,
                struct_symbol,
                field_index,
            } => {
                let object = self.read_operand(locals, object)?;
                let Value::Struct { id, ty } = object else {
                    return Err(RunError::Internal(
                        "field load object is not a struct handle".to_owned(),
                    ));
                };
                if ty != *struct_symbol {
                    return Err(RunError::Internal(
                        "field load struct type mismatch".to_owned(),
                    ));
                }
                let Some(HeapObject::Struct { fields, .. }) = self.heap.get(&id) else {
                    return Err(RunError::Internal(format!("invalid struct handle {id}")));
                };
                let value = fields.get(*field_index).cloned().ok_or_else(|| {
                    RunError::Internal(format!("field index {field_index} out of range"))
                })?;
                if matches!(value, Value::Uninit) {
                    return Err(RunError::Internal(format!(
                        "read of uninitialized field {field_index}"
                    )));
                }
                Self::write_local(locals, *dest, value)?;
            }
            InstructionKind::FieldStore {
                object,
                struct_symbol,
                field_index,
                value,
            } => {
                let object_value = locals
                    .get(object.index())
                    .and_then(|slot| slot.as_ref())
                    .cloned()
                    .ok_or_else(|| {
                        RunError::Internal("field store on uninitialized local".to_owned())
                    })?;
                let Value::Struct { id, ty } = object_value else {
                    return Err(RunError::Internal(
                        "field store object is not a struct handle".to_owned(),
                    ));
                };
                if ty != *struct_symbol {
                    return Err(RunError::Internal(
                        "field store struct type mismatch".to_owned(),
                    ));
                }
                let new_value = self.read_operand(locals, value)?;
                let old = match self.heap.get_mut(&id) {
                    Some(HeapObject::Struct { fields, .. }) => {
                        let slot = fields.get_mut(*field_index).ok_or_else(|| {
                            RunError::Internal(format!("field index {field_index} out of range"))
                        })?;
                        std::mem::replace(slot, new_value)
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid struct handle {id}")));
                    }
                };
                self.drop_value(old)?;
            }
            InstructionKind::EnumAlloc {
                dest,
                enum_symbol,
                variant_index,
            } => {
                let payload_len = self
                    .module
                    .enums
                    .iter()
                    .find(|enumeration| enumeration.symbol == *enum_symbol)
                    .and_then(|enumeration| enumeration.variants.get(*variant_index))
                    .map(|variant| variant.payload.len())
                    .ok_or_else(|| {
                        RunError::Internal(format!(
                            "unknown enum symbol/variant {enum_symbol}/{variant_index}"
                        ))
                    })?;
                let id = self.allocate(HeapObject::Enum {
                    variant_index: *variant_index,
                    fields: vec![Value::Uninit; payload_len],
                });
                Self::write_local(
                    locals,
                    *dest,
                    Value::Enum {
                        id,
                        ty: *enum_symbol,
                    },
                )?;
            }
            InstructionKind::EnumFieldStore {
                object,
                enum_symbol,
                variant_index,
                field_index,
                value,
            } => {
                let object_value = locals
                    .get(object.index())
                    .and_then(|slot| slot.as_ref())
                    .cloned()
                    .ok_or_else(|| {
                        RunError::Internal("enum field store on uninitialized local".to_owned())
                    })?;
                let Value::Enum { id, ty } = object_value else {
                    return Err(RunError::Internal(
                        "enum field store object is not an enum handle".to_owned(),
                    ));
                };
                if ty != *enum_symbol {
                    return Err(RunError::Internal(
                        "enum field store enum type mismatch".to_owned(),
                    ));
                }
                let new_value = self.read_operand(locals, value)?;
                let old = match self.heap.get_mut(&id) {
                    Some(HeapObject::Enum {
                        variant_index: active,
                        fields,
                    }) => {
                        if *active != *variant_index {
                            return Err(RunError::Internal(
                                "enum field store variant does not match the allocated variant"
                                    .to_owned(),
                            ));
                        }
                        let slot = fields.get_mut(*field_index).ok_or_else(|| {
                            RunError::Internal(format!(
                                "enum field index {field_index} out of range"
                            ))
                        })?;
                        std::mem::replace(slot, new_value)
                    }
                    _ => {
                        return Err(RunError::Internal(format!("invalid enum handle {id}")));
                    }
                };
                self.drop_value(old)?;
            }
            InstructionKind::EnumUnpack {
                object,
                enum_symbol,
                variant_index,
                dests,
            } => {
                let value = locals
                    .get_mut(object.index())
                    .and_then(|slot| slot.take())
                    .ok_or_else(|| {
                        RunError::Internal(format!("enum unpack from uninitialized local {object}"))
                    })?;
                let Value::Enum { id, ty } = value else {
                    return Err(RunError::Internal(
                        "enum unpack object is not an enum handle".to_owned(),
                    ));
                };
                if ty != *enum_symbol {
                    return Err(RunError::Internal(
                        "enum unpack enum type mismatch".to_owned(),
                    ));
                }
                let Some(HeapObject::Enum {
                    variant_index: active,
                    fields,
                }) = self.heap.remove(&id)
                else {
                    return Err(RunError::Internal(format!("invalid enum handle {id}")));
                };
                if active != *variant_index {
                    return Err(RunError::Internal(
                        "enum unpack variant does not match the active variant".to_owned(),
                    ));
                }
                if fields.len() != dests.len() {
                    return Err(RunError::Internal(
                        "enum unpack destination count does not match the payload".to_owned(),
                    ));
                }
                // Retire the shell exactly once; the transferred fields
                // keep their own allocations and are not dropped here.
                self.deallocations += 1;
                for (dest, field_value) in dests.iter().zip(fields) {
                    Self::write_local(locals, *dest, field_value)?;
                }
            }
            InstructionKind::ArrayAlloc {
                dest,
                element,
                length,
            } => {
                if *length > yom_types::MAX_ARRAY_LENGTH {
                    return Err(self.trap(TrapKind::AllocationFailed, span));
                }
                let id = self.allocate(HeapObject::Array {
                    values: vec![Value::Uninit; *length],
                });
                Self::write_local(
                    locals,
                    *dest,
                    Value::Array {
                        id,
                        element: *element,
                        length: *length,
                    },
                )?;
            }
            InstructionKind::IndexLoad {
                dest,
                object,
                index,
                length,
            } => {
                let object = self.read_operand(locals, object)?;
                let index_value = self.read_operand(locals, index)?;
                let Value::Array {
                    id,
                    element,
                    length: actual_length,
                } = object
                else {
                    return Err(RunError::Internal(
                        "index load object is not an array handle".to_owned(),
                    ));
                };
                if actual_length != *length {
                    return Err(RunError::Internal("index load length mismatch".to_owned()));
                }
                let index = Self::index_value(index_value)?;
                if index < 0 || index as usize >= actual_length {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                }
                let Some(HeapObject::Array { values, .. }) = self.heap.get(&id) else {
                    return Err(RunError::Internal(format!("invalid array handle {id}")));
                };
                let value = values
                    .get(index as usize)
                    .cloned()
                    .ok_or_else(|| RunError::Internal("array index out of range".to_owned()))?;
                if matches!(value, Value::Uninit) {
                    return Err(RunError::Internal(
                        "read of uninitialized array element".to_owned(),
                    ));
                }
                let _ = element;
                Self::write_local(locals, *dest, value)?;
            }
            InstructionKind::IndexStore {
                object,
                index,
                length,
                value,
            } => {
                let object_value = locals
                    .get(object.index())
                    .and_then(|slot| slot.as_ref())
                    .cloned()
                    .ok_or_else(|| {
                        RunError::Internal("index store on uninitialized local".to_owned())
                    })?;
                let index_value = self.read_operand(locals, index)?;
                let Value::Array {
                    id,
                    length: actual_length,
                    ..
                } = object_value
                else {
                    return Err(RunError::Internal(
                        "index store object is not an array handle".to_owned(),
                    ));
                };
                if actual_length != *length {
                    return Err(RunError::Internal("index store length mismatch".to_owned()));
                }
                let index = Self::index_value(index_value)?;
                if index < 0 || index as usize >= actual_length {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                }
                let new_value = self.read_operand(locals, value)?;
                let old = match self.heap.get_mut(&id) {
                    Some(HeapObject::Array { values, .. }) => {
                        let slot = values.get_mut(index as usize).ok_or_else(|| {
                            RunError::Internal("array index out of range".to_owned())
                        })?;
                        std::mem::replace(slot, new_value)
                    }
                    _ => return Err(RunError::Internal(format!("invalid array handle {id}"))),
                };
                self.drop_value(old)?;
            }
            InstructionKind::Clone { dest, source } => {
                let value = self.read_operand(locals, source)?;
                let cloned = self.clone_value(&value)?;
                Self::write_local(locals, *dest, cloned)?;
            }
            InstructionKind::IterNext {
                dest,
                root,
                cursor,
                slot,
                found,
                source,
                mode,
            } => {
                self.exec_iter_next(locals, *dest, *root, *cursor, *slot, *found, *source, *mode)?;
            }
            InstructionKind::IterWriteBack {
                value,
                root,
                slot,
                source,
            } => {
                self.exec_iter_write_back(locals, *value, *root, *slot, *source, span)?;
            }
            InstructionKind::Convert {
                destination,
                mode,
                operand,
                dest,
                ..
            } => {
                let input = self.read_operand(locals, &Operand::Local(*operand))?;
                let converted = convert_number(input, *destination);
                let result = if *mode == yom_types::ConversionMode::Total {
                    converted
                        .map_err(|_| RunError::Internal("invalid total conversion".into()))?
                } else {
                    let Type::Enum(ty) = function.locals[dest.index()].ty else {
                        return Err(RunError::Internal("missing conversion result".into()));
                    };
                    let (variant_index, payload) = match converted {
                        Ok(n) => (0, n),
                        Err(variant_index) => {
                            let shell = self
                                .module
                                .enums
                                .iter()
                                .find(|e| e.symbol == ty)
                                .ok_or_else(|| RunError::Internal("missing result shell".into()))?;
                            let Type::Enum(error) = shell.variants[1].payload[0].ty else {
                                return Err(RunError::Internal("missing conversion error".into()));
                            };
                            let id = self.allocate(HeapObject::Enum {
                                variant_index,
                                fields: vec![],
                            });
                            (1, Value::Enum { id, ty: error })
                        }
                    };
                    let id = self.allocate(HeapObject::Enum {
                        variant_index,
                        fields: vec![payload],
                    });
                    Value::Enum { id, ty }
                };
                Self::write_local(locals, *dest, result)?;
            }
            InstructionKind::Unary { dest, op, operand } => {
                let value = self.read_operand(locals, operand)?;
                let dest_ty = function
                    .locals
                    .get(dest.index())
                    .map(|local| local.ty)
                    .ok_or_else(|| RunError::Internal(format!("undefined local {dest}")))?;
                let result = match op {
                    UnaryOp::Not => match value {
                        Value::Bool(flag) => Value::Bool(!flag),
                        _ => {
                            return Err(RunError::Internal("`not` operand is not bool".to_owned()));
                        }
                    },
                    UnaryOp::Neg => {
                        let Some(primitive) = dest_ty.as_primitive() else {
                            return Err(RunError::Internal(
                                "`-` destination has invalid type".to_owned(),
                            ));
                        };
                        if primitive.is_signed_integer() {
                            let Value::Int(value) = value else {
                                return Err(RunError::Internal(
                                    "signed negation operand is not an int".to_owned(),
                                ));
                            };
                            match checked_neg(primitive, i128::from(value)) {
                                Ok(result) => Value::Int(result as i64),
                                Err(_) => return Err(self.trap(TrapKind::Overflow, span)),
                            }
                        } else if primitive == Primitive::F32 {
                            let Value::F32(value) = value else {
                                return Err(RunError::Internal(
                                    "f32 negation operand is not f32".to_owned(),
                                ));
                            };
                            Value::F32(-value)
                        } else if matches!(primitive, Primitive::F64 | Primitive::Float) {
                            let Value::F64(value) = value else {
                                return Err(RunError::Internal(
                                    "f64 negation operand is not f64".to_owned(),
                                ));
                            };
                            Value::F64(-value)
                        } else {
                            return Err(RunError::Internal(format!(
                                "negation is invalid for `{dest_ty}`"
                            )));
                        }
                    }
                };
                Self::write_local(locals, *dest, result)?;
            }
            InstructionKind::Binary {
                dest,
                op,
                operand_ty,
                lhs,
                rhs,
            } => {
                let left = self.read_operand(locals, lhs)?;
                let right = self.read_operand(locals, rhs)?;
                let result = self.exec_binary(*op, *operand_ty, left, right, span)?;
                Self::write_local(locals, *dest, result)?;
            }
            // P3.02 borrow markers have no runtime effect.
            InstructionKind::Borrow { .. }
            | InstructionKind::BorrowMut { .. }
            | InstructionKind::EndBorrow { .. } => {}
            InstructionKind::Call { dest, target, args } => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.read_operand(locals, arg)?);
                }
                match target {
                    CallTarget::Print => {
                        let Some(value) = values.first() else {
                            return Err(RunError::Internal(
                                "`print` called without arguments".to_owned(),
                            ));
                        };
                        let text = match value {
                            Value::String(id) => self.text_of(*id)?,
                            other => other.format_for_print(),
                        };
                        self.stdout.push_str(&text);
                        self.stdout.push('\n');
                    }
                    CallTarget::Foreign(_) => {
                        return Err(RunError::Unsupported {
                            code: DiagnosticCode::UNSUPPORTED_EXECUTION,
                            message: FOREIGN_UNSUPPORTED_MESSAGE.to_owned(),
                            span: Some(span),
                        });
                    }
                    CallTarget::Function(_) => unreachable!("handled by exec_instruction"),
                    CallTarget::DiscardResult => {
                        // Acknowledgement only (ADR-019): the argument
                        // was evaluated once into `values` above as an
                        // ordinary read; discarding has no runtime
                        // effect and the named owner stays live for
                        // its normal drop.
                    }
                    CallTarget::AssertEqInt | CallTarget::AssertNeInt => {
                        let not_equal = matches!(*target, CallTarget::AssertNeInt);
                        self.exec_testing_assertion(&values, span, not_equal)?;
                    }
                    CallTarget::Convert(_) => {
                        return Err(RunError::Internal("unlowered conversion".into()));
                    }
                    CallTarget::Clone => {
                        // Clone is emitted as InstructionKind::Clone by the
                        // lowering pass; retain a defensive implementation.
                        let Some(value) = values.first() else {
                            return Err(RunError::Internal("clone without arguments".to_owned()));
                        };
                        let cloned = self.clone_value(value)?;
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, cloned)?;
                        }
                    }
                    CallTarget::BufferNew => {
                        let id = self.allocate(HeapObject::Buffer {
                            bytes: Vec::new(),
                            capacity: 0,
                        });
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Buffer(id))?;
                        }
                    }
                    CallTarget::BufferPush => {
                        let Some(Value::Buffer(id)) = values.first() else {
                            return Err(RunError::Internal(
                                "buffer_push needs a buffer".to_owned(),
                            ));
                        };
                        let id = *id;
                        let byte =
                            values
                                .get(1)
                                .and_then(Self::unsigned_value)
                                .ok_or_else(|| {
                                    RunError::Internal("buffer_push needs a u8".to_owned())
                                })?;
                        self.reserve_buffer(id, 1, span)?;
                        match self.heap.get_mut(&id) {
                            Some(HeapObject::Buffer { bytes, .. }) => bytes.push(byte as u8),
                            _ => {
                                return Err(RunError::Internal("invalid buffer handle".to_owned()));
                            }
                        }
                    }
                    CallTarget::BufferGet => {
                        let Some(Value::Buffer(id)) = values.first() else {
                            return Err(RunError::Internal("buffer_get needs a buffer".to_owned()));
                        };
                        let index = values
                            .get(1)
                            .cloned()
                            .map(Self::index_value)
                            .transpose()?
                            .unwrap_or(-1);
                        let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get(id) else {
                            return Err(RunError::Internal("invalid buffer handle".to_owned()));
                        };
                        let len = bytes.len();
                        if index < 0 || index as usize >= len {
                            return Err(self.trap(TrapKind::BoundsCheck, span));
                        }
                        let byte = bytes[index as usize];
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Uint(u64::from(byte)))?;
                        }
                    }
                    CallTarget::DecodeUtf8 => {
                        self.exec_decode_utf8(&values, locals, *dest)?;
                    }
                    CallTarget::EncodeUtf8 => {
                        self.exec_encode_utf8(&values, locals, *dest, span)?;
                    }
                    CallTarget::BufferLen => {
                        let Some(Value::Buffer(id)) = values.first() else {
                            return Err(RunError::Internal("buffer_len needs a buffer".to_owned()));
                        };
                        let len = match self.heap.get(id) {
                            Some(HeapObject::Buffer { bytes, .. }) => bytes.len() as i64,
                            _ => {
                                return Err(RunError::Internal("invalid buffer handle".to_owned()));
                            }
                        };
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Int(len))?;
                        }
                    }
                    CallTarget::WriteStdout | CallTarget::WriteStderr => {
                        let diagnostic = matches!(target, CallTarget::WriteStderr);
                        self.exec_write_stream(&values, locals, *dest, diagnostic)?;
                    }
                    CallTarget::StringLen => {
                        let Some(Value::String(id)) = values.first() else {
                            return Err(RunError::Internal("string_len needs a string".to_owned()));
                        };
                        let len = self.text_of(*id)?.len() as i64;
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Int(len))?;
                        }
                    }
                    CallTarget::HashValue => {
                        let Some(value) = values.first() else {
                            return Err(RunError::Internal("hash needs a value".to_owned()));
                        };
                        let hash = match value {
                            Value::Bool(value) => i64::from(*value),
                            Value::Int(value) => *value,
                            Value::Uint(value) => *value as i64,
                            Value::String(id) => {
                                let mut hash: u64 = 14695981039346656037;
                                for byte in self.text_of(*id)?.bytes() {
                                    hash ^= u64::from(byte);
                                    hash = hash.wrapping_mul(1099511628211);
                                }
                                hash as i64
                            }
                            _ => {
                                return Err(RunError::Internal(
                                    "hash needs a hashable primitive value".to_owned(),
                                ));
                            }
                        };
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Int(hash))?;
                        }
                    }
                    CallTarget::ArrayLen => {
                        let Some(Value::Array { id, .. }) = values.first() else {
                            return Err(RunError::Internal("len needs an array".to_owned()));
                        };
                        let len = match self.heap.get(id) {
                            Some(HeapObject::Array { values }) => values.len() as i64,
                            _ => {
                                return Err(RunError::Internal("invalid array handle".to_owned()));
                            }
                        };
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Int(len))?;
                        }
                    }
                    CallTarget::IntToString => {
                        let Some(value) = values.first() else {
                            return Err(RunError::Internal("to_string needs a value".to_owned()));
                        };
                        let text = match value {
                            Value::Bool(value) => value.to_string(),
                            Value::Int(value) => value.to_string(),
                            Value::Uint(value) => value.to_string(),
                            Value::F32(value) => format_float_g((*value).into()),
                            Value::F64(value) => format_float_g(*value),
                            Value::String(id) => self.text_of(*id)?.to_owned(),
                            _ => {
                                return Err(RunError::Internal(
                                    "to_string needs a primitive value".to_owned(),
                                ));
                            }
                        };
                        let id = self.allocate(HeapObject::String(text));
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::String(id))?;
                        }
                    }
                    CallTarget::MonotonicNs => {
                        self.exec_monotonic_ns(locals, *dest, span)?;
                    }
                    CallTarget::UnixNs => {
                        self.exec_unix_ns(locals, *dest, span)?;
                    }
                    CallTarget::ReadLine => {
                        self.exec_read_line(function, locals, *dest)?;
                    }
                    CallTarget::StringByteAt => {
                        self.exec_string_byte_at(&values, locals, *dest, span)?;
                    }
                    CallTarget::StringSlice => {
                        self.exec_string_slice(&values, locals, *dest, span)?;
                    }
                    CallTarget::AllocCount => {
                        if let Some(dest) = dest {
                            Self::write_local(locals, *dest, Value::Int(self.allocations as i64))?;
                        }
                    }
                    CallTarget::FreeCount => {
                        if let Some(dest) = dest {
                            Self::write_local(
                                locals,
                                *dest,
                                Value::Int(self.deallocations as i64),
                            )?;
                        }
                    }
                    CallTarget::LiveAllocations => {
                        if let Some(dest) = dest {
                            Self::write_local(
                                locals,
                                *dest,
                                Value::Int(self.allocations as i64 - self.deallocations as i64),
                            )?;
                        }
                    }
                    CallTarget::Env(op) => {
                        self.exec_env_op(function, locals, *op, *dest, args, &values)?;
                    }
                    CallTarget::Collection {
                        op,
                        hash,
                        equals,
                        copy_a,
                        copy_b,
                    } => {
                        self.exec_collection_call(
                            function, locals, *dest, *op, *hash, *equals, *copy_a, *copy_b, args,
                            &values, span,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_monotonic_ns(
        &mut self,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        // Trusted private clock read (P3.40): nanoseconds elapsed
        // since the first monotonic read in this process, from the
        // platform monotonic clock (`Instant`), so readings never
        // decrease and a wall-clock adjustment cannot move them.
        // The origin is arbitrary and process-local, exactly like
        // the native backends; only differences are meaningful.
        static MONOTONIC_EPOCH: std::sync::OnceLock<std::time::Instant> =
            std::sync::OnceLock::new();
        let epoch = MONOTONIC_EPOCH.get_or_init(std::time::Instant::now);
        let elapsed = epoch.elapsed().as_nanos();
        let value = i64::try_from(elapsed).map_err(|_| self.trap(TrapKind::Overflow, span))?;
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::Int(value))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_unix_ns(
        &mut self,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        // Trusted private clock read (P3.40): nanoseconds since
        // the Unix epoch from the wall clock, negative before the
        // epoch. A wall-clock adjustment moves this reading; use
        // the monotonic read for elapsed time.
        let value = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(duration) => i64::try_from(duration.as_nanos())
                .map_err(|_| self.trap(TrapKind::Overflow, span))?,
            Err(error) => {
                let nanos = error.duration().as_nanos();
                if nanos == 9223372036854775808u128 {
                    i64::MIN
                } else {
                    let magnitude =
                        i64::try_from(nanos).map_err(|_| self.trap(TrapKind::Overflow, span))?;
                    -magnitude
                }
            }
        };
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::Int(value))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_read_line(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-020): build
        // the ordinary `Result[string, InputError]`
        // enum in the destination slot. A tracked
        // string is allocated only on validated
        // success; errors allocate only the two enum
        // shells (input error, then result).
        let Some(dest_local) = dest else {
            return Err(RunError::Internal(
                "`__read_line` call has no destination".to_owned(),
            ));
        };
        let dest_ty = function
            .locals
            .get(dest_local.index())
            .map(|local| local.ty)
            .ok_or_else(|| RunError::Internal(format!("undefined local {dest_local}")))?;
        let Type::Enum(result_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`__read_line` destination type `{dest_ty}` is not a Result"
            )));
        };
        let result_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == result_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown result enum {result_symbol}")))?;
        let variant_index = |name: &str| {
            result_info
                .variants
                .iter()
                .position(|variant| variant.name == name)
                .ok_or_else(|| {
                    RunError::Internal(format!(
                        "result enum `{}` has no `{name}` variant",
                        result_info.name
                    ))
                })
        };
        let ok_index = variant_index("Ok")?;
        let err_index = variant_index("Err")?;
        let err_payload_ty = result_info
            .variants
            .get(err_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        let result_value = match read_line_from(&mut *self.input) {
            Ok(text) => {
                let string_id = self.allocate(HeapObject::String(text));
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: vec![Value::String(string_id)],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Err(tag) => {
                let Some(Type::Enum(input_symbol)) = err_payload_ty else {
                    return Err(RunError::Internal(
                        "`__read_line` result has no InputError payload".to_owned(),
                    ));
                };
                let input_info = self
                    .module
                    .enums
                    .iter()
                    .find(|info| info.symbol == input_symbol)
                    .cloned()
                    .ok_or_else(|| {
                        RunError::Internal(format!("unknown input error enum {input_symbol}"))
                    })?;
                let input_index = input_info
                    .variants
                    .iter()
                    .position(|variant| variant.discriminant == tag as u32)
                    .ok_or_else(|| {
                        RunError::Internal(format!("input error tag {tag} has no variant"))
                    })?;
                let input_id = self.allocate(HeapObject::Enum {
                    variant_index: input_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: err_index,
                    fields: vec![Value::Enum {
                        id: input_id,
                        ty: input_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    /// Returns the destination local and its declared type for a trusted
    /// env operation, or an internal error when the call has no (or an
    /// out-of-range) destination. The verifier requires exactly one
    /// fresh destination for every non-void env operation.
    fn env_destination(
        function: &MirFunction,
        dest: Option<crate::ir::LocalId>,
        name: &str,
    ) -> Result<(crate::ir::LocalId, Type), RunError> {
        let Some(dest_local) = dest else {
            return Err(RunError::Internal(format!(
                "`{name}` call has no destination"
            )));
        };
        let dest_ty = function
            .locals
            .get(dest_local.index())
            .map(|local| local.ty)
            .ok_or_else(|| RunError::Internal(format!("undefined local {dest_local}")))?;
        Ok((dest_local, dest_ty))
    }

    /// Finds a variant by name in trusted result/enum metadata, mirroring
    /// `exec_read_line`. Exact tags and payload shapes are the verifier's
    /// contract; the interpreter only needs the declaration-order index.
    fn env_enum_variant(info: &MirEnum, variant: &str) -> Result<usize, RunError> {
        info.variants
            .iter()
            .position(|candidate| candidate.name == variant)
            .ok_or_else(|| {
                RunError::Internal(format!("enum `{}` has no `{variant}` variant", info.name))
            })
    }

    /// Finds a closed OS error variant by its canonical name and
    /// re-checks that its declared discriminant is the exact tag
    /// the adapter reported, mirroring the `InvalidText` tag check
    /// in `exec_env_args`: the interpreter/native status mapping
    /// keys on that tag, so a lookalike enum must fail here rather
    /// than materialize a mis-tagged error value.
    fn checked_os_error_variant(
        info: &MirEnum,
        variant: &str,
        tag: u32,
    ) -> Result<usize, RunError> {
        let index = Self::env_enum_variant(info, variant)?;
        let discriminant = info
            .variants
            .get(index)
            .map(|candidate| candidate.discriminant);
        if discriminant != Some(tag) {
            return Err(RunError::Internal(format!(
                "`{}` `{variant}` variant does not carry tag {tag}",
                info.name
            )));
        }
        Ok(index)
    }

    /// Resolves the `Result` destination of a trusted OS operation
    /// to its enum symbol, `Ok`/`Err` variant indices and error
    /// enum identity, before any host effect or tracked allocation.
    /// The full canonical shape (payload order/types, layout) is
    /// the verifier's contract; this re-checks only the identities
    /// the interpreter relies on, exactly like `exec_env_args`.
    #[allow(clippy::type_complexity)]
    fn os_result_destination(
        &self,
        function: &MirFunction,
        dest: Option<crate::ir::LocalId>,
        name: &str,
    ) -> Result<
        (
            crate::ir::LocalId,
            SymbolId,
            MirEnum,
            usize,
            usize,
            SymbolId,
        ),
        RunError,
    > {
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        let Type::Enum(result_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not a Result"
            )));
        };
        let result_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == result_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown result enum {result_symbol}")))?;
        let ok_index = Self::env_enum_variant(&result_info, "Ok")?;
        let err_index = Self::env_enum_variant(&result_info, "Err")?;
        let err_payload_ty = result_info
            .variants
            .get(err_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        let Some(Type::Enum(error_symbol)) = err_payload_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` result has no error-enum payload"
            )));
        };
        Ok((
            dest_local,
            result_symbol,
            result_info,
            ok_index,
            err_index,
            error_symbol,
        ))
    }

    /// Finds the error-enum metadata named by an OS result's `Err`
    /// payload identity.
    fn os_error_info(&self, error_symbol: SymbolId) -> Result<MirEnum, RunError> {
        self.module
            .enums
            .iter()
            .find(|info| info.symbol == error_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown error enum {error_symbol}")))
    }

    /// Resolves and fully validates the canonical `JsonError` enum
    /// metadata named by `json_symbol` (ADR-030, D-A4-3): name
    /// `JsonError`, Copy, payload offset 8, layout 16/8, nine
    /// variants in tag order whose tags 0..=5 each carry one `int`
    /// payload at offset 8 and whose tags 6..=8 are unit. Anything
    /// else — a lookalike with the same spellings but the wrong
    /// payloads, tags or layout — is an internal error before any
    /// allocation, exactly like a missing enum.
    fn json_error_info(&self, json_symbol: SymbolId, name: &str) -> Result<MirEnum, RunError> {
        let info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == json_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown JsonError enum {json_symbol}")))?;
        let expected_names = [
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
        if info.name != "JsonError"
            || !info.copyable
            || info.payload_offset != 8
            || info.layout != (Layout { size: 16, align: 8 })
            || info.variants.len() != expected_names.len()
        {
            return Err(RunError::Internal(format!(
                "`{name}` error enum `{}` is not the canonical JsonError",
                info.name
            )));
        }
        for (tag, variant) in info.variants.iter().enumerate() {
            let payload_ok = if tag < 6 {
                variant.payload.len() == 1
                    && variant.payload[0].ty == Type::int()
                    && variant.payload[0].offset == 8
            } else {
                variant.payload.is_empty()
            };
            if variant.name != expected_names[tag]
                || variant.discriminant != tag as u32
                || !payload_ok
            {
                return Err(RunError::Internal(format!(
                    "`{name}` JsonError variant {tag} is not canonical: `{}` tag {}",
                    variant.name, variant.discriminant
                )));
            }
        }
        Ok(info)
    }

    /// Resolves and fully validates the `Result[expected_ok,
    /// JsonError]` destination of one JSON operation before any
    /// operand is read or any allocation is counted: destination
    /// local typed as an enum, exactly `Ok` (tag 0) then `Err`
    /// (tag 1), payload offset 8, layout 16/8, the expected
    /// copyability for `expected_ok`, an `Ok` payload of exactly
    /// `expected_ok` at offset 8, an `Err` payload of exactly the
    /// canonical `JsonError` enum at offset 8.
    fn json_result_destination(
        &self,
        function: &MirFunction,
        dest: Option<crate::ir::LocalId>,
        name: &str,
        expected_ok: Type,
        expected_copyable: bool,
    ) -> Result<JsonResultDestination, RunError> {
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        let Type::Enum(result_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not a Result"
            )));
        };
        let result_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == result_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown result enum {result_symbol}")))?;
        let canonical_shape = matches!(
            result_info.variants.as_slice(),
            [ok, err]
                if ok.name == "Ok"
                    && ok.discriminant == 0
                    && err.name == "Err"
                    && err.discriminant == 1
        );
        if !canonical_shape {
            return Err(RunError::Internal(format!(
                "`{name}` result enum `{}` is not the canonical Ok/Err shape",
                result_info.name
            )));
        }
        if result_info.payload_offset != 8
            || result_info.layout != (Layout { size: 16, align: 8 })
            || result_info.copyable != expected_copyable
        {
            return Err(RunError::Internal(format!(
                "`{name}` result enum `{}` has the wrong layout or copyability for a JSON result",
                result_info.name
            )));
        }
        let ok_payload = &result_info.variants[0].payload;
        if ok_payload.len() != 1 || ok_payload[0].ty != expected_ok || ok_payload[0].offset != 8 {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not `{expected_ok}`"
            )));
        }
        let err_payload = &result_info.variants[1].payload;
        if err_payload.len() != 1 || err_payload[0].offset != 8 {
            return Err(RunError::Internal(format!(
                "`{name}` result has no canonical JsonError payload"
            )));
        }
        let Some(Type::Enum(json_symbol)) = err_payload.first().map(|field| field.ty) else {
            return Err(RunError::Internal(format!(
                "`{name}` result has no canonical JsonError payload"
            )));
        };
        let json_info = self.json_error_info(json_symbol, name)?;
        Ok(JsonResultDestination {
            dest_local,
            result_symbol,
            ok_index: 0,
            err_index: 1,
            json_symbol,
            json_info,
        })
    }

    /// Resolves the nested `Option[JsonValue]` identity of a
    /// `JsonField`/`JsonAt` destination before the full JSON result
    /// destination is validated: the result's `Ok` payload must be
    /// an enum whose variants are exactly unit `None` (tag 0) and
    /// `Some(JsonValue)` (tag 1, payload at offset 8), with payload
    /// offset 8, layout 16/8 and non-Copy. Returns the option enum
    /// symbol and its `None`/`Some` variant indices.
    fn json_option_destination(
        &self,
        function: &MirFunction,
        dest: Option<crate::ir::LocalId>,
        name: &str,
    ) -> Result<(SymbolId, usize, usize), RunError> {
        let (_dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        let Type::Enum(result_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not a Result"
            )));
        };
        let result_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == result_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown result enum {result_symbol}")))?;
        let canonical_shape = matches!(
            result_info.variants.as_slice(),
            [ok, err]
                if ok.name == "Ok"
                    && ok.discriminant == 0
                    && err.name == "Err"
                    && err.discriminant == 1
        );
        if !canonical_shape {
            return Err(RunError::Internal(format!(
                "`{name}` result enum `{}` is not the canonical Ok/Err shape",
                result_info.name
            )));
        }
        let ok_payload = &result_info.variants[0].payload;
        if ok_payload.len() != 1 || ok_payload[0].offset != 8 {
            return Err(RunError::Internal(format!(
                "`{name}` result has no Option payload"
            )));
        }
        let Some(Type::Enum(option_symbol)) = ok_payload.first().map(|field| field.ty) else {
            return Err(RunError::Internal(format!(
                "`{name}` result has no Option payload"
            )));
        };
        let option_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == option_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown option enum {option_symbol}")))?;
        let canonical_option = matches!(
            option_info.variants.as_slice(),
            [none, some]
                if none.name == "None"
                    && none.discriminant == 0
                    && none.payload.is_empty()
                    && some.name == "Some"
                    && some.discriminant == 1
                    && some.payload.len() == 1
                    && some.payload[0].ty == Type::JsonValue
                    && some.payload[0].offset == 8
        );
        if !canonical_option
            || option_info.payload_offset != 8
            || option_info.layout != (Layout { size: 16, align: 8 })
            || option_info.copyable
        {
            return Err(RunError::Internal(format!(
                "`{name}` Option payload is not Option[JsonValue]"
            )));
        }
        Ok((option_symbol, 0, 1))
    }

    /// Returns the heap id of a JSON operand value, or an internal
    /// error when the operand is not a sealed `JsonValue` handle.
    fn json_value_id(value: &Value, name: &str) -> Result<u64, RunError> {
        match value {
            Value::Json(id) => Ok(*id),
            _ => Err(RunError::Internal(format!("`{name}` needs a JSON value"))),
        }
    }

    /// Allocates the canonical `JsonError` shell for `error` inside
    /// a validated JSON result destination. Tags 0..=5 carry the
    /// engine offset as their single `int` payload; tags 6..=8 are
    /// unit. The variant is resolved by canonical name and tag
    /// before the shell allocation is counted.
    fn allocate_json_error_value(
        &mut self,
        destination: &JsonResultDestination,
        error: json::JsonError,
    ) -> Result<Value, RunError> {
        let variant_index = Self::checked_os_error_variant(
            &destination.json_info,
            error.variant_name(),
            error.tag(),
        )?;
        let fields = match error.offset() {
            Some(offset) if error.tag() < 6 => vec![Value::Int(offset)],
            None if error.tag() >= 6 => Vec::new(),
            other => {
                return Err(RunError::Internal(format!(
                    "JsonError tag {} carries offset {other:?}, which does not match its payload shape",
                    error.tag()
                )));
            }
        };
        let id = self.allocate(HeapObject::Enum {
            variant_index,
            fields,
        });
        Ok(Value::Enum {
            id,
            ty: destination.json_symbol,
        })
    }

    /// Allocates the `Ok(payload)` shell of a validated JSON result.
    fn json_result_ok(&mut self, destination: &JsonResultDestination, payload: Value) -> Value {
        let id = self.allocate(HeapObject::Enum {
            variant_index: destination.ok_index,
            fields: vec![payload],
        });
        Value::Enum {
            id,
            ty: destination.result_symbol,
        }
    }

    /// Allocates the `Err(JsonError)` shells of a validated JSON
    /// result: one error shell, then the result shell.
    fn json_result_err(
        &mut self,
        destination: &JsonResultDestination,
        error: json::JsonError,
    ) -> Result<Value, RunError> {
        let error_value = self.allocate_json_error_value(destination, error)?;
        let id = self.allocate(HeapObject::Enum {
            variant_index: destination.err_index,
            fields: vec![error_value],
        });
        Ok(Value::Enum {
            id,
            ty: destination.result_symbol,
        })
    }

    /// Builds the `Result[Option[JsonValue], JsonError]` value of a
    /// `field`/`at` extraction: present allocates the fresh subtree
    /// owner (three tracked allocations) plus the `Some` and
    /// result shells, absent allocates only the two shells, and a
    /// wrong-kind error allocates only the error and result shells.
    fn json_extract_result(
        &mut self,
        destination: &JsonResultDestination,
        option_symbol: SymbolId,
        none_index: usize,
        some_index: usize,
        extracted: Result<Option<json::JsonValue>, json::JsonError>,
    ) -> Result<Value, RunError> {
        match extracted {
            Ok(Some(value)) => {
                let payload = self.allocate_json_value(value);
                let option_id = self.allocate(HeapObject::Enum {
                    variant_index: some_index,
                    fields: vec![payload],
                });
                let option_value = Value::Enum {
                    id: option_id,
                    ty: option_symbol,
                };
                Ok(self.json_result_ok(destination, option_value))
            }
            Ok(None) => {
                let option_id = self.allocate(HeapObject::Enum {
                    variant_index: none_index,
                    fields: Vec::new(),
                });
                let option_value = Value::Enum {
                    id: option_id,
                    ty: option_symbol,
                };
                Ok(self.json_result_ok(destination, option_value))
            }
            Err(error) => self.json_result_err(destination, error),
        }
    }

    fn reserve_buffer(
        &mut self,
        id: u64,
        additional: usize,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        let failed = self.trap(TrapKind::AllocationFailed, span);
        let Some(HeapObject::Buffer { bytes, capacity }) = self.heap.get_mut(&id) else {
            return Err(RunError::Internal("invalid buffer handle".into()));
        };
        let Some(needed) = bytes
            .len()
            .checked_add(additional)
            .filter(|n| *n <= 1_000_000_000)
        else {
            return Err(failed);
        };
        let mut next = *capacity;
        if needed > next {
            if next == 0 {
                next = 8;
            }
            while next < needed {
                next *= 2;
                if next > 1_000_000_000 {
                    return Err(failed);
                }
            }
        }
        if next > bytes.capacity() && bytes.try_reserve_exact(next - bytes.len()).is_err() {
            return Err(failed);
        }
        if next != *capacity {
            self.allocations += 1;
            if *capacity > 0 {
                self.deallocations += 1;
            }
            *capacity = next;
        }
        Ok(())
    }

    fn exec_buffer_op(
        &mut self,
        op: EnvOp,
        values: &[Value],
        span: SourceSpan,
    ) -> Result<(), RunError> {
        let invalid = || RunError::Internal("invalid private buffer operands".into());
        let index = |i: usize| match values.get(i) {
            Some(Value::Int(n)) => usize::try_from(*n).map_err(|_| invalid()),
            _ => Err(invalid()),
        };
        let range = |start: usize, count: usize, len: usize| {
            start
                .checked_add(count)
                .filter(|e| *e <= len)
                .map(|end| start..end)
                .ok_or_else(invalid)
        };
        let Some(Value::Buffer(id)) = values.first() else {
            return Err(invalid());
        };
        match op {
            EnvOp::BufferReserve => self.reserve_buffer(*id, index(1)?, span)?,
            EnvOp::BufferAppendRange => {
                let Some(Value::Buffer(source)) = values.get(1) else {
                    return Err(invalid());
                };
                if source == id {
                    return Err(invalid());
                }
                let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get(source) else {
                    return Err(invalid());
                };
                let src = range(index(2)?, index(3)?, bytes.len())?;
                self.reserve_buffer(*id, src.len(), span)?;
                let [
                    Some(HeapObject::Buffer { bytes, .. }),
                    Some(HeapObject::Buffer { bytes: other, .. }),
                ] = self.heap.get_disjoint_mut([id, source])
                else {
                    return Err(invalid());
                };
                bytes.extend_from_slice(&other[src]);
            }
            EnvOp::BufferStore | EnvOp::BufferCopyWithin => {
                let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get_mut(id) else {
                    return Err(invalid());
                };
                if op == EnvOp::BufferStore {
                    let value = values
                        .get(2)
                        .and_then(Self::unsigned_value)
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(invalid)?;
                    *bytes.get_mut(index(1)?).ok_or_else(invalid)? = value;
                } else {
                    let src = range(index(1)?, index(3)?, bytes.len())?;
                    let dst = range(index(2)?, src.len(), bytes.len())?;
                    bytes.copy_within(src, dst.start);
                }
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_env_op(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        op: EnvOp,
        dest: Option<crate::ir::LocalId>,
        args: &[Operand],
        values: &[Value],
    ) -> Result<(), RunError> {
        // Trusted private operations (ADR-029, ADR-030): the five
        // argument operations, `Get`, `ReadText` and `WriteText`,
        // and the eight JSON operations, dispatched by the verified
        // `EnvOp` identity, never by name spelling. Arity and modes
        // come from the one descriptor table (`EnvOp::modes`,
        // mirrored by `EnvOp::signature`); the verifier has already
        // enforced exact shapes, borrow windows and destinations,
        // and this interpreter re-checks the parts it relies on
        // before touching the heap or (for the filesystem
        // operations) the host filesystem. The JSON operations are
        // pure: they re-check every destination identity before any
        // tracked allocation and never touch the host. No host
        // arguments or process environment are read: `Args`
        // materializes only the explicitly injected startup
        // snapshot, and `Get` consults only the injected child
        // environment. `ProcessRun` is the one dispatch that
        // spawns a host child (through the private adapter in
        // `process.rs`, never a Yom-supplied wait provider); the
        // three process accessors are pure copies out of the
        // sealed output record. The lookup/filesystem/JSON/process
        // helpers are separate `#[inline(never)]` functions (below)
        // so their frames stay off the recursive instruction path.
        let name = op.trusted().name();
        let modes = op.modes();
        if args.len() != modes.len() || values.len() != modes.len() {
            return Err(RunError::Internal(format!(
                "`{name}` expects {} argument(s), found {}",
                modes.len(),
                args.len()
            )));
        }
        match op {
            EnvOp::Args => self.exec_env_args(function, locals, dest, name),
            EnvOp::EmptyArgs => {
                let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
                if dest_ty != Type::Arguments {
                    return Err(RunError::Internal(format!(
                        "`{name}` destination type `{dest_ty}` is not Arguments"
                    )));
                }
                let value = self.allocate_arguments(Vec::new());
                Self::write_local(locals, dest_local, value)?;
                Ok(())
            }
            EnvOp::Append => {
                if dest.is_some() {
                    return Err(RunError::Internal(format!(
                        "`{name}` is void and takes no destination"
                    )));
                }
                self.exec_env_append(locals, args, values, modes, name)
            }
            EnvOp::Count => {
                let Some(Value::Arguments(arguments_id)) = values.first() else {
                    return Err(RunError::Internal(format!(
                        "`{name}` needs an arguments list"
                    )));
                };
                let count = match self.heap.get(arguments_id) {
                    Some(HeapObject::Arguments { entries }) => entries.len(),
                    _ => {
                        return Err(RunError::Internal(format!(
                            "invalid arguments handle {arguments_id}"
                        )));
                    }
                };
                let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
                if dest_ty != Type::int() {
                    return Err(RunError::Internal(format!(
                        "`{name}` destination type `{dest_ty}` is not int"
                    )));
                }
                Self::write_local(locals, dest_local, Value::Int(count as i64))?;
                Ok(())
            }
            EnvOp::At => {
                let Some(Value::Arguments(arguments_id)) = values.first() else {
                    return Err(RunError::Internal(format!(
                        "`{name}` needs an arguments list"
                    )));
                };
                let arguments_id = *arguments_id;
                let index = values
                    .get(1)
                    .and_then(|value| match value {
                        Value::Int(value) => Some(*value),
                        _ => None,
                    })
                    .ok_or_else(|| RunError::Internal(format!("`{name}` needs an int index")))?;
                let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
                let Type::Enum(option_symbol) = dest_ty else {
                    return Err(RunError::Internal(format!(
                        "`{name}` destination type `{dest_ty}` is not an Option"
                    )));
                };
                let option_info = self
                    .module
                    .enums
                    .iter()
                    .find(|info| info.symbol == option_symbol)
                    .cloned()
                    .ok_or_else(|| {
                        RunError::Internal(format!("unknown option enum {option_symbol}"))
                    })?;
                let none_index = Self::env_enum_variant(&option_info, "None")?;
                let some_index = Self::env_enum_variant(&option_info, "Some")?;
                // A negative or past-end index is `None`, never a trap;
                // the entry text is copied only on a hit, so the fresh
                // string outlives the list.
                let hit = match self.heap.get(&arguments_id) {
                    Some(HeapObject::Arguments { entries }) => usize::try_from(index)
                        .ok()
                        .and_then(|position| entries.get(position))
                        .cloned(),
                    _ => {
                        return Err(RunError::Internal(format!(
                            "invalid arguments handle {arguments_id}"
                        )));
                    }
                };
                let result_value = match hit {
                    Some(text) => {
                        let string_id = self.allocate(HeapObject::String(text));
                        let id = self.allocate(HeapObject::Enum {
                            variant_index: some_index,
                            fields: vec![Value::String(string_id)],
                        });
                        Value::Enum {
                            id,
                            ty: option_symbol,
                        }
                    }
                    None => {
                        let id = self.allocate(HeapObject::Enum {
                            variant_index: none_index,
                            fields: Vec::new(),
                        });
                        Value::Enum {
                            id,
                            ty: option_symbol,
                        }
                    }
                };
                Self::write_local(locals, dest_local, result_value)?;
                Ok(())
            }
            EnvOp::Get => self.exec_env_get(function, locals, dest, values, modes, name),
            EnvOp::BufferStore
            | EnvOp::BufferReserve
            | EnvOp::BufferAppendRange
            | EnvOp::BufferCopyWithin => self.exec_buffer_op(op, values, function.span),
            EnvOp::ReadText | EnvOp::ReadBytes => {
                self.exec_fs_read(function, locals, dest, values, op, name)
            }
            EnvOp::WriteText | EnvOp::WriteBytes => {
                self.exec_fs_write(function, locals, dest, values, op, name)
            }
            EnvOp::JsonParse => self.exec_json_parse(function, locals, dest, values, modes, name),
            EnvOp::JsonSerialize => {
                self.exec_json_serialize(function, locals, dest, values, modes, name)
            }
            EnvOp::JsonField => self.exec_json_field(function, locals, dest, values, modes, name),
            EnvOp::JsonAt => self.exec_json_at(function, locals, dest, values, modes, name),
            EnvOp::JsonAsString => {
                self.exec_json_as_string(function, locals, dest, values, modes, name)
            }
            EnvOp::JsonAsInt => self.exec_json_as_int(function, locals, dest, values, modes, name),
            EnvOp::JsonAsBool => {
                self.exec_json_as_bool(function, locals, dest, values, modes, name)
            }
            EnvOp::JsonIsNull => {
                self.exec_json_is_null(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessRun => self.exec_process_run(function, locals, dest, values, modes, name),
            EnvOp::ProcessRunWithLimit => {
                self.exec_process_run_with_limit(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessRunStreamed => {
                self.exec_process_run_streamed(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessStdout => self.exec_process_stream(
                function,
                locals,
                ProcessStreamArgs {
                    dest,
                    values,
                    modes,
                    name,
                    stderr_stream: false,
                },
            ),
            EnvOp::ProcessStderr => self.exec_process_stream(
                function,
                locals,
                ProcessStreamArgs {
                    dest,
                    values,
                    modes,
                    name,
                    stderr_stream: true,
                },
            ),
            EnvOp::ProcessStatus => {
                self.exec_process_status(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessSpawn => {
                self.exec_process_spawn(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessPump => {
                self.exec_process_pump(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessStdoutChunk => self.exec_process_child_chunk(
                function,
                locals,
                ProcessStreamArgs {
                    dest,
                    values,
                    modes,
                    name,
                    stderr_stream: false,
                },
            ),
            EnvOp::ProcessStderrChunk => self.exec_process_child_chunk(
                function,
                locals,
                ProcessStreamArgs {
                    dest,
                    values,
                    modes,
                    name,
                    stderr_stream: true,
                },
            ),
            EnvOp::ProcessCloseStdin => {
                self.exec_process_close_stdin(function, locals, dest, values, modes, name)
            }
            EnvOp::ProcessExited => self.exec_process_child_bool(
                function,
                locals,
                ProcessChildBoolArgs {
                    dest,
                    values,
                    modes,
                    name,
                    query: ProcessChildBoolQuery::Exited,
                },
            ),
            EnvOp::ProcessDone => self.exec_process_child_bool(
                function,
                locals,
                ProcessChildBoolArgs {
                    dest,
                    values,
                    modes,
                    name,
                    query: ProcessChildBoolQuery::Done,
                },
            ),
            EnvOp::ProcessFinish => self.exec_process_finish(
                function,
                locals,
                ProcessFinishArgs {
                    dest,
                    values,
                    modes,
                    name,
                    cancel: false,
                },
            ),
            EnvOp::ProcessCancel => self.exec_process_finish(
                function,
                locals,
                ProcessFinishArgs {
                    dest,
                    values,
                    modes,
                    name,
                    cancel: true,
                },
            ),
            EnvOp::ProcessStdinClosed => self.exec_process_child_bool(
                function,
                locals,
                ProcessChildBoolArgs {
                    dest,
                    values,
                    modes,
                    name,
                    query: ProcessChildBoolQuery::StdinClosed,
                },
            ),
        }
    }

    #[inline(never)]
    fn exec_env_args(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        name: &str,
    ) -> Result<(), RunError> {
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        let Type::Enum(result_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not a Result"
            )));
        };
        let result_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == result_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown result enum {result_symbol}")))?;
        let ok_index = Self::env_enum_variant(&result_info, "Ok")?;
        let err_index = Self::env_enum_variant(&result_info, "Err")?;
        // Strict native injection (ADR-029): validate the entire raw
        // snapshot before any tracked allocation, check `OsStr::to_str`
        // and reject embedded NUL, and preserve the raw units so a
        // repeated call observes the same snapshot. A failure creates
        // no partial list or strings — only the two enum shells.
        let valid = self
            .startup_arguments
            .iter()
            .all(|unit| unit.to_str().is_some_and(|text| !text.contains('\0')));
        let result_value = if valid {
            let entries = self
                .startup_arguments
                .iter()
                .map(|unit| {
                    unit.to_str()
                        .expect("validated startup argument")
                        .to_owned()
                })
                .collect();
            let arguments = self.allocate_arguments(entries);
            let id = self.allocate(HeapObject::Enum {
                variant_index: ok_index,
                fields: vec![arguments],
            });
            Value::Enum {
                id,
                ty: result_symbol,
            }
        } else {
            let err_payload_ty = result_info
                .variants
                .get(err_index)
                .and_then(|variant| variant.payload.first())
                .map(|field| field.ty);
            let Some(Type::Enum(env_symbol)) = err_payload_ty else {
                return Err(RunError::Internal(
                    "`__env_args` result has no EnvError payload".to_owned(),
                ));
            };
            let env_info = self
                .module
                .enums
                .iter()
                .find(|info| info.symbol == env_symbol)
                .cloned()
                .ok_or_else(|| {
                    RunError::Internal(format!("unknown env error enum {env_symbol}"))
                })?;
            // Startup materialization can only fail as InvalidText:
            // tag 1 inside the Err tag.
            let invalid_text_index = Self::env_enum_variant(&env_info, "InvalidText")?;
            let discriminant = env_info
                .variants
                .get(invalid_text_index)
                .map(|variant| variant.discriminant);
            if discriminant != Some(1) {
                return Err(RunError::Internal(
                    "EnvError `InvalidText` variant does not carry tag 1".to_owned(),
                ));
            }
            let env_id = self.allocate(HeapObject::Enum {
                variant_index: invalid_text_index,
                fields: Vec::new(),
            });
            let id = self.allocate(HeapObject::Enum {
                variant_index: err_index,
                fields: vec![Value::Enum {
                    id: env_id,
                    ty: env_symbol,
                }],
            });
            Value::Enum {
                id,
                ty: result_symbol,
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_env_append(
        &mut self,
        locals: &mut [Option<Value>],
        args: &[Operand],
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // `__env_append(mut args, move value)`: the descriptor's take
        // slot owns the transferred string; the mut slot is mutated in
        // place through its handle value (never a slot writeback).
        if modes.get(1) != Some(&ParamMode::Take) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not take its string operand"
            )));
        }
        let Some(Value::Arguments(arguments_id)) = values.first() else {
            return Err(RunError::Internal(format!(
                "`{name}` needs an arguments list"
            )));
        };
        let arguments_id = *arguments_id;
        let Some(Value::String(string_id)) = values.get(1) else {
            return Err(RunError::Internal(format!(
                "`{name}` needs a string to append"
            )));
        };
        let string_id = *string_id;
        let Some(Operand::Local(string_local)) = args.get(1) else {
            return Err(RunError::Internal(format!(
                "`{name}` take operand must be a local"
            )));
        };
        let string_local = *string_local;
        if matches!(args.first(), Some(Operand::Local(local)) if *local == string_local) {
            return Err(RunError::Internal(format!("`{name}` operands alias")));
        }
        let holds_transferred = matches!(
            locals
                .get(string_local.index())
                .and_then(|slot| slot.as_ref()),
            Some(Value::String(id)) if *id == string_id
        );
        if !holds_transferred {
            return Err(RunError::Internal(format!(
                "`{name}` take operand {string_local} does not hold its string"
            )));
        }
        let len_before = match self.heap.get(&arguments_id) {
            Some(HeapObject::Arguments { entries }) => entries.len(),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid arguments handle {arguments_id}"
                )));
            }
        };
        // Transfer the string without cloning or freeing it: remove its
        // heap object and move the text into the list. The source local
        // is retired, but its allocation is counted as freed only when
        // the list drops (when every entry is freed there).
        let Some(HeapObject::String(text)) = self.heap.remove(&string_id) else {
            return Err(RunError::Internal(format!(
                "invalid string handle {string_id}"
            )));
        };
        match locals.get_mut(string_local.index()) {
            Some(slot) => *slot = None,
            None => {
                return Err(RunError::Internal(format!(
                    "take operand {string_local} is out of range"
                )));
            }
        }
        self.note_arguments_growth(len_before);
        match self.heap.get_mut(&arguments_id) {
            Some(HeapObject::Arguments { entries }) => entries.push(text),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid arguments handle {arguments_id}"
                )));
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_env_get(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-029): `env.get(name)` ->
        // `Result[Option[string], EnvError]` over the child-only
        // injected snapshot. The name operand is read-only and
        // stays live; every destination/enum identity is resolved
        // before the lookup, and a tracked string/Option/Result
        // shell is allocated only for the validated outcome
        // (present adds the string, absent adds only the two
        // shells, an error adds the error and result shells). The
        // snapshot lookup itself is untracked host input, exactly
        // like native `getenv`.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its string operand"
            )));
        }
        let (dest_local, result_symbol, result_info, ok_index, err_index, env_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_ty = result_info
            .variants
            .get(ok_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        let Some(Type::Enum(option_symbol)) = ok_payload_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` result has no Option payload"
            )));
        };
        let option_info = self
            .module
            .enums
            .iter()
            .find(|info| info.symbol == option_symbol)
            .cloned()
            .ok_or_else(|| RunError::Internal(format!("unknown option enum {option_symbol}")))?;
        let none_index = Self::env_enum_variant(&option_info, "None")?;
        let some_index = Self::env_enum_variant(&option_info, "Some")?;
        let env_info = self.os_error_info(env_symbol)?;
        let Some(Value::String(name_id)) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a string name")));
        };
        let name_text = self.text_of(*name_id)?;
        let result_value = match env::get(&self.environment, &name_text) {
            Ok(Some(text)) => {
                let string_id = self.allocate(HeapObject::String(text));
                let option_id = self.allocate(HeapObject::Enum {
                    variant_index: some_index,
                    fields: vec![Value::String(string_id)],
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: vec![Value::Enum {
                        id: option_id,
                        ty: option_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Ok(None) => {
                let option_id = self.allocate(HeapObject::Enum {
                    variant_index: none_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: vec![Value::Enum {
                        id: option_id,
                        ty: option_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Err(error) => {
                let error_index =
                    Self::checked_os_error_variant(&env_info, error.variant_name(), error.tag())?;
                let env_id = self.allocate(HeapObject::Enum {
                    variant_index: error_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: err_index,
                    fields: vec![Value::Enum {
                        id: env_id,
                        ty: env_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_fs_read(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        op: EnvOp,
        name: &str,
    ) -> Result<(), RunError> {
        let (dest_local, result_symbol, _result_info, ok_index, err_index, file_symbol) =
            self.os_result_destination(function, dest, name)?;
        let file_info = self.os_error_info(file_symbol)?;
        let Some(Value::String(path_id)) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a string path")));
        };
        let path_text = self.text_of(*path_id)?;
        let result = match (op, values) {
            (EnvOp::ReadText, [_]) => fs::read_text(&path_text)
                .map(|text| Value::String(self.allocate(HeapObject::String(text)))),
            (EnvOp::ReadBytes, [_, Value::Int(limit)]) => {
                fs::read_bytes(&path_text, *limit).map(|bytes| {
                    let capacity = bytes.len();
                    if capacity > 0 {
                        self.allocations += 1;
                    }
                    Value::Buffer(self.allocate(HeapObject::Buffer { bytes, capacity }))
                })
            }
            _ => return Err(RunError::Internal("invalid file read operands".into())),
        };
        let result_value = match result {
            Ok(payload) => {
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: vec![payload],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Err(error) => {
                let error_index =
                    Self::checked_os_error_variant(&file_info, error.variant_name(), error.tag())?;
                let file_id = self.allocate(HeapObject::Enum {
                    variant_index: error_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: err_index,
                    fields: vec![Value::Enum {
                        id: file_id,
                        ty: file_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_fs_write(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        op: EnvOp,
        name: &str,
    ) -> Result<(), RunError> {
        let (dest_local, result_symbol, _result_info, ok_index, err_index, file_symbol) =
            self.os_result_destination(function, dest, name)?;
        let file_info = self.os_error_info(file_symbol)?;
        let Some(Value::String(path_id)) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a string path")));
        };
        let result = match (op, values.get(1)) {
            (EnvOp::WriteText, Some(Value::String(id))) => {
                fs::write_text(&self.text_of(*path_id)?, &self.text_of(*id)?)
            }
            (EnvOp::WriteText, _) => {
                return Err(RunError::Internal(format!("`{name}` needs a string text")));
            }
            (EnvOp::WriteBytes, Some(Value::Buffer(id))) => {
                let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get(id) else {
                    return Err(RunError::Internal("invalid file buffer".into()));
                };
                fs::write_bytes(&self.text_of(*path_id)?, bytes)
            }
            _ => return Err(RunError::Internal("invalid file write operands".into())),
        };
        let result_value = match result {
            Ok(()) => {
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: Vec::new(),
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Err(error) => {
                let error_index =
                    Self::checked_os_error_variant(&file_info, error.variant_name(), error.tag())?;
                let file_id = self.allocate(HeapObject::Enum {
                    variant_index: error_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: err_index,
                    fields: vec![Value::Enum {
                        id: file_id,
                        ty: file_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    /// Returns the heap id of a process operand value, or an
    /// internal error when the operand is not a sealed
    /// `ProcessOutput` handle.
    fn process_output_id(value: &Value, name: &str) -> Result<u64, RunError> {
        match value {
            Value::ProcessOutput(id) => Ok(*id),
            _ => Err(RunError::Internal(format!(
                "`{name}` needs a process output"
            ))),
        }
    }

    #[inline(never)]
    fn exec_process_run(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        if !matches!(modes, [ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        self.exec_process_run_inner(
            function,
            locals,
            dest,
            values,
            name,
            ProcessRunMode::Uncapped,
        )
    }

    #[inline(never)]
    fn exec_process_run_with_limit(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // `process.run_with_limit(executable, args, max_bytes)`:
        // all three operands read-only; the integer budget is
        // extracted here and validated (negative after
        // executable validation) by the adapter.
        if !matches!(modes, [ParamMode::Read, ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        let Some(Value::Int(limit)) = values.get(2) else {
            return Err(RunError::Internal(format!("`{name}` needs an int limit")));
        };
        let limit = *limit;
        self.exec_process_run_inner(
            function,
            locals,
            dest,
            values,
            name,
            ProcessRunMode::Limited(limit),
        )
    }

    #[inline(never)]
    fn exec_process_run_streamed(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        if !matches!(modes, [ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        self.exec_process_run_inner(
            function,
            locals,
            dest,
            values,
            name,
            ProcessRunMode::Streamed,
        )
    }

    #[inline(never)]
    fn exec_process_run_inner(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        name: &str,
        run_mode: ProcessRunMode,
    ) -> Result<(), RunError> {
        // Trusted private operations (ADR-029, process-host):
        // `process.run` / `run_with_limit` / `run_streamed` ->
        // `Result[ProcessOutput, ProcessError]` through the
        // private adapter in `process.rs`. The launch operands
        // are read-only and stay live; the result destination,
        // its `ProcessOutput` Ok payload and the canonical
        // `ProcessError` identity are resolved before any spawn,
        // so a forged call has no host effect. Success allocates
        // the sealed owner (counted by `allocate_process_output`;
        // empty buffers for a streamed run) plus the result
        // shell; failure allocates only the error and result
        // shells and exposes no partial output. The wait
        // provider is the production one: no Yom value can
        // supply or reach an injection seam here.
        let (dest_local, result_symbol, result_info, ok_index, err_index, error_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_ty = result_info
            .variants
            .get(ok_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        if ok_payload_ty != Some(Type::ProcessOutput) {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not ProcessOutput"
            )));
        }
        let error_info = self.os_error_info(error_symbol)?;
        let Some(Value::String(executable_id)) = values.first() else {
            return Err(RunError::Internal(format!(
                "`{name}` needs a string executable"
            )));
        };
        let Some(Value::Arguments(arguments_id)) = values.get(1) else {
            return Err(RunError::Internal(format!(
                "`{name}` needs an arguments list"
            )));
        };
        let arguments_id = *arguments_id;
        let executable = self.text_of(*executable_id)?;
        let arg_entries = match self.heap.get(&arguments_id) {
            Some(HeapObject::Arguments { entries }) => entries.clone(),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid arguments handle {arguments_id}"
                )));
            }
        };
        let outcome = match run_mode {
            ProcessRunMode::Uncapped => process::run(&executable, &arg_entries),
            ProcessRunMode::Limited(limit) => {
                process::run_with_limit(&executable, &arg_entries, limit)
            }
            ProcessRunMode::Streamed => process::run_streamed(&executable, &arg_entries),
        };
        let result_value = match outcome {
            Ok(captured) => {
                let (signaled, code) = match captured.termination {
                    process::Termination::Exited(code) => (false, code),
                    process::Termination::Signaled(code) => (true, code),
                };
                let payload =
                    self.allocate_process_output(captured.stdout, captured.stderr, signaled, code);
                let id = self.allocate(HeapObject::Enum {
                    variant_index: ok_index,
                    fields: vec![payload],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
            Err(error) => {
                let error_index =
                    Self::checked_os_error_variant(&error_info, error.variant_name(), error.tag())?;
                let error_id = self.allocate(HeapObject::Enum {
                    variant_index: error_index,
                    fields: Vec::new(),
                });
                let id = self.allocate(HeapObject::Enum {
                    variant_index: err_index,
                    fields: vec![Value::Enum {
                        id: error_id,
                        ty: error_symbol,
                    }],
                });
                Value::Enum {
                    id,
                    ty: result_symbol,
                }
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_stream(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        args: ProcessStreamArgs<'_>,
    ) -> Result<(), RunError> {
        let ProcessStreamArgs {
            dest,
            values,
            modes,
            name,
            stderr_stream,
        } = args;
        // Trusted private operations (ADR-029): `process.stdout`
        // / `process.stderr` `(output)` -> `buffer`, an
        // independent copy of one captured stream. The
        // destination must be exactly `buffer` before the output
        // is read; the copy counts its ordinary buffer handle
        // plus one capacity allocation when non-empty, exactly
        // like a native buffer clone.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its process output operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        if dest_ty != Type::primitive(Primitive::Buffer) {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not buffer"
            )));
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!(
                "`{name}` needs a process output"
            )));
        };
        let id = Self::process_output_id(value, name)?;
        let bytes = match self.heap.get(&id) {
            Some(HeapObject::ProcessOutput { stdout, stderr, .. }) => {
                if stderr_stream {
                    stderr.clone()
                } else {
                    stdout.clone()
                }
            }
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid process output handle {id}"
                )));
            }
        };
        let capacity = Self::buffer_clone_capacity(bytes.len())?;
        if capacity > 0 {
            self.allocations += 1;
        }
        let buffer_id = self.allocate(HeapObject::Buffer { bytes, capacity });
        Self::write_local(locals, dest_local, Value::Buffer(buffer_id))?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_status(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-029): `process.status`
        // `(output)` -> `Termination`, the Copy record stored in
        // the sealed output. The destination enum is validated
        // as the canonical `Termination` (Copy, exactly
        // `Exited(int)` tag 0 then `Signaled(int)` tag 1) before
        // the output is read; the operation allocates only the
        // enum shell.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its process output operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        let Type::Enum(termination_symbol) = dest_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not a Termination"
            )));
        };
        let termination_info = self.os_error_info(termination_symbol)?;
        if termination_info.name != "Termination"
            || !termination_info.copyable
            || termination_info.variants.len() != 2
        {
            return Err(RunError::Internal(format!(
                "`{name}` termination enum `{}` is not the canonical Termination",
                termination_info.name
            )));
        }
        let mut variant_indices = [0usize; 2];
        for (slot, (variant_name, tag)) in [("Exited", 0u32), ("Signaled", 1u32)].iter().enumerate()
        {
            let index = Self::checked_os_error_variant(&termination_info, variant_name, *tag)?;
            let payload = &termination_info.variants[index].payload;
            if payload.len() != 1 || payload[0].ty != Type::int() {
                return Err(RunError::Internal(format!(
                    "`{name}` Termination `{variant_name}` variant does not carry one int payload"
                )));
            }
            variant_indices[slot] = index;
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!(
                "`{name}` needs a process output"
            )));
        };
        let id = Self::process_output_id(value, name)?;
        let (signaled, code) = match self.heap.get(&id) {
            Some(HeapObject::ProcessOutput { signaled, code, .. }) => (*signaled, *code),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid process output handle {id}"
                )));
            }
        };
        let variant_index = variant_indices[usize::from(signaled)];
        let result_id = self.allocate(HeapObject::Enum {
            variant_index,
            fields: vec![Value::Int(code)],
        });
        Self::write_local(
            locals,
            dest_local,
            Value::Enum {
                id: result_id,
                ty: termination_symbol,
            },
        )?;
        Ok(())
    }

    /// Returns the heap id of a child operand value, or an
    /// internal error when the operand is not a sealed `Child`
    /// handle (ADR-031).
    fn child_id(value: &Value, name: &str) -> Result<u64, RunError> {
        match value {
            Value::Child(id) => Ok(*id),
            _ => Err(RunError::Internal(format!("`{name}` needs a child"))),
        }
    }

    /// Returns the live interactive owner for a child heap id, or
    /// an internal error for a forged or retired handle. The
    /// borrow is host-side only: a read-mode Yom operand still
    /// names the same heap id afterwards, and mut-mode operands
    /// are mutated in place through that id, exactly like sealed
    /// `Arguments` appends.
    fn child_state_mut(
        &mut self,
        child_id: u64,
        name: &str,
    ) -> Result<&mut process::InteractiveChild, RunError> {
        self.children
            .get_mut(&child_id)
            .ok_or_else(|| RunError::Internal(format!("`{name}` invalid child handle {child_id}")))
    }

    /// Allocates the `Ok(payload)` shell of a validated process
    /// result (unit `Ok` when `payload` is `None`).
    fn process_result_ok(
        &mut self,
        result_symbol: SymbolId,
        ok_index: usize,
        payload: Option<Value>,
    ) -> Value {
        let id = self.allocate(HeapObject::Enum {
            variant_index: ok_index,
            fields: payload.into_iter().collect(),
        });
        Value::Enum {
            id,
            ty: result_symbol,
        }
    }

    /// Allocates the `Err(ProcessError)` shells of a validated
    /// process result: one unit error shell, then the result shell.
    fn process_result_err(
        &mut self,
        result_symbol: SymbolId,
        err_index: usize,
        error_symbol: SymbolId,
        error_info: &MirEnum,
        error: process::ProcessError,
    ) -> Result<Value, RunError> {
        let error_index =
            Self::checked_os_error_variant(error_info, error.variant_name(), error.tag())?;
        let error_id = self.allocate(HeapObject::Enum {
            variant_index: error_index,
            fields: Vec::new(),
        });
        let id = self.allocate(HeapObject::Enum {
            variant_index: err_index,
            fields: vec![Value::Enum {
                id: error_id,
                ty: error_symbol,
            }],
        });
        Ok(Value::Enum {
            id,
            ty: result_symbol,
        })
    }

    /// Validates that `ty` is the canonical `Termination` enum
    /// (Copy, exactly `Exited(int)` tag 0 then `Signaled(int)`
    /// tag 1) and returns its symbol and variant indices. Used by
    /// the interactive `finish`/`cancel` results before any
    /// child is mutated.
    fn checked_termination_type(
        &self,
        ty: Type,
        name: &str,
    ) -> Result<(SymbolId, [usize; 2]), RunError> {
        let Type::Enum(symbol) = ty else {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{ty}` is not a Termination"
            )));
        };
        let info = self.os_error_info(symbol)?;
        if info.name != "Termination" || !info.copyable || info.variants.len() != 2 {
            return Err(RunError::Internal(format!(
                "`{name}` termination enum `{}` is not the canonical Termination",
                info.name
            )));
        }
        let mut variant_indices = [0usize; 2];
        for (slot, (variant_name, tag)) in [("Exited", 0u32), ("Signaled", 1u32)].iter().enumerate()
        {
            let index = Self::checked_os_error_variant(&info, variant_name, *tag)?;
            let payload = &info.variants[index].payload;
            if payload.len() != 1 || payload[0].ty != Type::int() {
                return Err(RunError::Internal(format!(
                    "`{name}` Termination `{variant_name}` variant does not carry one int payload"
                )));
            }
            variant_indices[slot] = index;
        }
        Ok((symbol, variant_indices))
    }

    /// Allocates the canonical `Termination` enum shell for one
    /// adapter termination record.
    fn allocate_termination_value(
        &mut self,
        symbol: SymbolId,
        variant_indices: [usize; 2],
        termination: process::Termination,
    ) -> Value {
        let (slot, code) = match termination {
            process::Termination::Exited(code) => (0, code),
            process::Termination::Signaled(code) => (1, code),
        };
        let id = self.allocate(HeapObject::Enum {
            variant_index: variant_indices[slot],
            fields: vec![Value::Int(code)],
        });
        Value::Enum { id, ty: symbol }
    }

    #[inline(never)]
    fn exec_process_spawn(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-031): `process.spawn(
        // executable, args)` -> `Result[Child, ProcessError]`
        // through the interactive adapter in `process.rs`. The
        // launch operands are read-only and stay live; the result
        // destination and its `Child` Ok payload are resolved
        // before any spawn, so a forged call has no host effect.
        // Success allocates the sealed child owner (counted by
        // `allocate_child`) plus the result shell; failure
        // allocates only the error and result shells.
        if !matches!(modes, [ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        let (dest_local, result_symbol, result_info, ok_index, err_index, error_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_ty = result_info
            .variants
            .get(ok_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        if ok_payload_ty != Some(Type::Child) {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not Child"
            )));
        }
        let error_info = self.os_error_info(error_symbol)?;
        let Some(Value::String(executable_id)) = values.first() else {
            return Err(RunError::Internal(format!(
                "`{name}` needs a string executable"
            )));
        };
        let Some(Value::Arguments(arguments_id)) = values.get(1) else {
            return Err(RunError::Internal(format!(
                "`{name}` needs an arguments list"
            )));
        };
        let arguments_id = *arguments_id;
        let executable = self.text_of(*executable_id)?;
        let arg_entries = match self.heap.get(&arguments_id) {
            Some(HeapObject::Arguments { entries }) => entries.clone(),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid arguments handle {arguments_id}"
                )));
            }
        };
        let result_value = match process::spawn(&executable, &arg_entries) {
            Ok(child) => {
                let payload = self.allocate_child(child);
                self.process_result_ok(result_symbol, ok_index, Some(payload))
            }
            Err(error) => {
                self.process_result_err(result_symbol, err_index, error_symbol, &error_info, error)?
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_pump(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-031): `process.pump(mut
        // child, input, offset, timeout_ms)` -> `Result[int,
        // ProcessError]`. The child operand names its owner by
        // heap id and is mutated in place; the input buffer is
        // borrowed directly from the separate buffer heap (the
        // adapter validates offset/timeout before any I/O or
        // chunk replacement). A validation-passing pump — success
        // or a Capture/Wait step error, drained included —
        // replaces both native chunk buffers, counted by
        // `account_child_chunk_replacement` from the chunk
        // emptiness before and after the step; an `InvalidArgument`
        // pump replaces nothing. The result shell is the only
        // other allocation.
        if !matches!(
            modes,
            [
                ParamMode::Mut,
                ParamMode::Read,
                ParamMode::Read,
                ParamMode::Read
            ]
        ) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not mut/read its operands"
            )));
        }
        let (dest_local, result_symbol, result_info, ok_index, err_index, error_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_ty = result_info
            .variants
            .get(ok_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        if ok_payload_ty != Some(Type::int()) {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not int"
            )));
        }
        let error_info = self.os_error_info(error_symbol)?;
        let Some(child_value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a child")));
        };
        let child_id = Self::child_id(child_value, name)?;
        let Some(Value::Buffer(buffer_id)) = values.get(1) else {
            return Err(RunError::Internal(format!("`{name}` needs a buffer input")));
        };
        let buffer_id = *buffer_id;
        let offset = match values.get(2) {
            Some(Value::Int(offset)) => *offset,
            _ => return Err(RunError::Internal(format!("`{name}` needs an int offset"))),
        };
        let timeout_ms = match values.get(3) {
            Some(Value::Int(timeout_ms)) => *timeout_ms,
            _ => return Err(RunError::Internal(format!("`{name}` needs an int timeout"))),
        };
        let input_bytes = match self.heap.get(&buffer_id) {
            Some(HeapObject::Buffer { bytes, .. }) => bytes,
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid buffer handle {buffer_id}"
                )));
            }
        };
        let (outcome, old_nonempty, new_nonempty) = {
            let child = self.children.get_mut(&child_id).ok_or_else(|| {
                RunError::Internal(format!("`{name}` invalid child handle {child_id}"))
            })?;
            let old_nonempty = [
                !child.stdout_chunk().is_empty(),
                !child.stderr_chunk().is_empty(),
            ];
            let outcome = child.pump(input_bytes, offset, timeout_ms);
            let new_nonempty = [
                !child.stdout_chunk().is_empty(),
                !child.stderr_chunk().is_empty(),
            ];
            (outcome, old_nonempty, new_nonempty)
        };
        // Every pump outcome other than the pre-I/O validation
        // failure replaced the chunk buffers inside the adapter.
        if !matches!(outcome, Err(process::ProcessError::InvalidArgument)) {
            self.account_child_chunk_replacement(old_nonempty, new_nonempty);
        }
        let result_value = match outcome {
            Ok(accepted) => {
                self.process_result_ok(result_symbol, ok_index, Some(Value::Int(accepted)))
            }
            Err(error) => {
                self.process_result_err(result_symbol, err_index, error_symbol, &error_info, error)?
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_child_chunk(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        args: ProcessStreamArgs<'_>,
    ) -> Result<(), RunError> {
        let ProcessStreamArgs {
            dest,
            values,
            modes,
            name,
            stderr_stream,
        } = args;
        // Trusted private operations (ADR-031):
        // `process.stdout_chunk(child)` / `stderr_chunk(child)`
        // -> `buffer`, an independent copy of the latest chunk.
        // The destination must be exactly `buffer` before the
        // child is read; the copy counts its ordinary buffer
        // handle plus one capacity allocation when non-empty,
        // exactly like a `ProcessOutput` stream copy.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its child operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        if dest_ty != Type::primitive(Primitive::Buffer) {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not buffer"
            )));
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a child")));
        };
        let child_id = Self::child_id(value, name)?;
        let bytes = {
            let child = self.child_state_mut(child_id, name)?;
            if stderr_stream {
                child.stderr_chunk().to_vec()
            } else {
                child.stdout_chunk().to_vec()
            }
        };
        let capacity = Self::buffer_clone_capacity(bytes.len())?;
        if capacity > 0 {
            self.allocations += 1;
        }
        let buffer_id = self.allocate(HeapObject::Buffer { bytes, capacity });
        Self::write_local(locals, dest_local, Value::Buffer(buffer_id))?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_close_stdin(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-031):
        // `process.close_stdin(mut child)` -> `Result[void,
        // ProcessError]`: the idempotent stdin EOF. Success
        // allocates only the unit result shell.
        if !matches!(modes, [ParamMode::Mut]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not mut its child operand"
            )));
        }
        let (dest_local, result_symbol, result_info, ok_index, err_index, error_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_empty = result_info
            .variants
            .get(ok_index)
            .is_some_and(|variant| variant.payload.is_empty());
        if !ok_payload_empty {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not void"
            )));
        }
        let error_info = self.os_error_info(error_symbol)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a child")));
        };
        let child_id = Self::child_id(value, name)?;
        let outcome = {
            let child = self.child_state_mut(child_id, name)?;
            child.close_stdin()
        };
        let result_value = match outcome {
            Ok(()) => self.process_result_ok(result_symbol, ok_index, None),
            Err(error) => {
                self.process_result_err(result_symbol, err_index, error_symbol, &error_info, error)?
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_child_bool(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        args: ProcessChildBoolArgs<'_>,
    ) -> Result<(), RunError> {
        let ProcessChildBoolArgs {
            dest,
            values,
            modes,
            name,
            query,
        } = args;
        // Trusted private operations (ADR-031): `exited(child)`,
        // `done(child)` and `stdin_closed(child)` -> `bool`. The
        // destination must be exactly `bool` before the child is
        // consulted; the queries are pure reads of the cached
        // observed state and never poll the OS.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its child operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        if dest_ty != Type::bool() {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not bool"
            )));
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a child")));
        };
        let child_id = Self::child_id(value, name)?;
        let answer = {
            let child = self.child_state_mut(child_id, name)?;
            match query {
                ProcessChildBoolQuery::Exited => child.exited(),
                ProcessChildBoolQuery::Done => child.done(),
                ProcessChildBoolQuery::StdinClosed => child.stdin_closed(),
            }
        };
        Self::write_local(locals, dest_local, Value::Bool(answer))?;
        Ok(())
    }

    #[inline(never)]
    fn exec_process_finish(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        args: ProcessFinishArgs<'_>,
    ) -> Result<(), RunError> {
        let ProcessFinishArgs {
            dest,
            values,
            modes,
            name,
            cancel,
        } = args;
        // Trusted private operations (ADR-031):
        // `process.finish(mut child)` / `cancel(mut child)` ->
        // `Result[Termination, ProcessError]`. The result and
        // its canonical `Termination` payload are fully validated
        // before the child is mutated. Success allocates the
        // termination shell plus the result shell; failure
        // allocates only the error and result shells.
        if !matches!(modes, [ParamMode::Mut]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not mut its child operand"
            )));
        }
        let (dest_local, result_symbol, result_info, ok_index, err_index, error_symbol) =
            self.os_result_destination(function, dest, name)?;
        let ok_payload_ty = result_info
            .variants
            .get(ok_index)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty);
        let Some(ok_payload_ty) = ok_payload_ty else {
            return Err(RunError::Internal(format!(
                "`{name}` result Ok payload is not Termination"
            )));
        };
        let (termination_symbol, variant_indices) =
            self.checked_termination_type(ok_payload_ty, name)?;
        let error_info = self.os_error_info(error_symbol)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a child")));
        };
        let child_id = Self::child_id(value, name)?;
        let outcome = {
            let child = self.child_state_mut(child_id, name)?;
            if cancel {
                child.cancel()
            } else {
                child.finish()
            }
        };
        let result_value = match outcome {
            Ok(termination) => {
                let payload = self.allocate_termination_value(
                    termination_symbol,
                    variant_indices,
                    termination,
                );
                self.process_result_ok(result_symbol, ok_index, Some(payload))
            }
            Err(error) => {
                self.process_result_err(result_symbol, err_index, error_symbol, &error_info, error)?
            }
        };
        Self::write_local(locals, dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_parse(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.parse(text)` ->
        // `Result[JsonValue, JsonError]` over the private engine.
        // The text operand is read-only and stays live; the result
        // destination and its canonical `JsonError` are fully
        // validated before the text is read, and tracked allocations
        // happen only for the validated outcome (success: the owner,
        // three allocations, plus the result shell; failure: the
        // error and result shells, carrying the engine offset for
        // tags 0..=5). Parser scratch inside the engine is untracked
        // and dropped on every exit path.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its string operand"
            )));
        }
        let destination =
            self.json_result_destination(function, dest, name, Type::JsonValue, false)?;
        let Some(Value::String(text_id)) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a string text")));
        };
        let text = self.text_of(*text_id)?;
        let result_value = match json::parse(&text) {
            Ok(value) => {
                let payload = self.allocate_json_value(value);
                self.json_result_ok(&destination, payload)
            }
            Err(error) => self.json_result_err(&destination, error)?,
        };
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_serialize(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.serialize`
        // `(value)` -> `string`, the compact form copied out of the
        // owner. The destination must be exactly `string` before
        // the value is read; the fresh string counts its one
        // ordinary tracked allocation and the operand stays live.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its JSON operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        if dest_ty != Type::primitive(Primitive::String) {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not string"
            )));
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let text = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::serialize(value),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let string_id = self.allocate(HeapObject::String(text));
        Self::write_local(locals, dest_local, Value::String(string_id))?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_field(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.field(value,
        // key)` -> `Result[Option[JsonValue], JsonError]`. Both
        // operands are read-only and stay live; the nested
        // `Option[JsonValue]` and canonical `JsonError` identities
        // are validated before either operand is read. A present
        // member allocates a fresh independent subtree owner plus
        // the two shells, absence allocates only the shells, and a
        // non-object wrong kind allocates only the error shells.
        if !matches!(modes, [ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        let (option_symbol, none_index, some_index) =
            self.json_option_destination(function, dest, name)?;
        let destination =
            self.json_result_destination(function, dest, name, Type::Enum(option_symbol), false)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let Some(Value::String(key_id)) = values.get(1) else {
            return Err(RunError::Internal(format!("`{name}` needs a string key")));
        };
        let key = self.text_of(*key_id)?;
        let extracted = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::field(value, &key),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let result_value = self.json_extract_result(
            &destination,
            option_symbol,
            none_index,
            some_index,
            extracted,
        )?;
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_at(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.at(value,
        // index)` -> `Result[Option[JsonValue], JsonError]`, the
        // indexed counterpart of `field`: a present element is a
        // fresh independent subtree owner, a negative or past-end
        // index is absence, and a non-array is `WrongKind`.
        if !matches!(modes, [ParamMode::Read, ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its operands"
            )));
        }
        let (option_symbol, none_index, some_index) =
            self.json_option_destination(function, dest, name)?;
        let destination =
            self.json_result_destination(function, dest, name, Type::Enum(option_symbol), false)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let index = match values.get(1) {
            Some(Value::Int(index)) => *index,
            _ => {
                return Err(RunError::Internal(format!("`{name}` needs an int index")));
            }
        };
        let extracted = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::at(value, index),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let result_value = self.json_extract_result(
            &destination,
            option_symbol,
            none_index,
            some_index,
            extracted,
        )?;
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_as_string(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.as_string(value)`
        // -> `Result[string, JsonError]`. Success allocates the fresh
        // decoded string (one allocation) plus the result shell;
        // a wrong kind allocates only the unit error and result
        // shells.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its JSON operand"
            )));
        }
        let destination = self.json_result_destination(
            function,
            dest,
            name,
            Type::primitive(Primitive::String),
            false,
        )?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let decoded = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::as_string(value),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let result_value = match decoded {
            Ok(text) => {
                let string_id = self.allocate(HeapObject::String(text));
                self.json_result_ok(&destination, Value::String(string_id))
            }
            Err(error) => self.json_result_err(&destination, error)?,
        };
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_as_int(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.as_int(value)`
        // -> `Result[int, JsonError]`. Success allocates only the
        // result shell; `WrongKind`, `NotInteger` and `OutOfRange`
        // are unit errors allocating the error and result shells.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its JSON operand"
            )));
        }
        let destination = self.json_result_destination(function, dest, name, Type::int(), true)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let decoded = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::as_int(value),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let result_value = match decoded {
            Ok(number) => self.json_result_ok(&destination, Value::Int(number)),
            Err(error) => self.json_result_err(&destination, error)?,
        };
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_as_bool(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.as_bool(value)`
        // -> `Result[bool, JsonError]`, like `as_int` but with only
        // the `WrongKind` unit error.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its JSON operand"
            )));
        }
        let destination = self.json_result_destination(function, dest, name, Type::bool(), true)?;
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let decoded = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::as_bool(value),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        let result_value = match decoded {
            Ok(flag) => self.json_result_ok(&destination, Value::Bool(flag)),
            Err(error) => self.json_result_err(&destination, error)?,
        };
        Self::write_local(locals, destination.dest_local, result_value)?;
        Ok(())
    }

    #[inline(never)]
    fn exec_json_is_null(
        &mut self,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        values: &[Value],
        modes: &[ParamMode],
        name: &str,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-030): `json.is_null(value)`
        // -> `bool`, the one infallible JSON read. The destination
        // must be exactly `bool` before the value is read, and the
        // operation allocates nothing.
        if !matches!(modes, [ParamMode::Read]) {
            return Err(RunError::Internal(format!(
                "`{name}` descriptor does not read its JSON operand"
            )));
        }
        let (dest_local, dest_ty) = Self::env_destination(function, dest, name)?;
        if dest_ty != Type::bool() {
            return Err(RunError::Internal(format!(
                "`{name}` destination type `{dest_ty}` is not bool"
            )));
        }
        let Some(value) = values.first() else {
            return Err(RunError::Internal(format!("`{name}` needs a JSON value")));
        };
        let id = Self::json_value_id(value, name)?;
        let flag = match self.heap.get(&id) {
            Some(HeapObject::JsonValue { value }) => json::is_null(value),
            _ => {
                return Err(RunError::Internal(format!(
                    "invalid json value handle {id}"
                )));
            }
        };
        Self::write_local(locals, dest_local, Value::Bool(flag))?;
        Ok(())
    }

    #[inline(never)]
    fn exec_string_byte_at(
        &mut self,
        values: &[Value],
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-020):
        // checked UTF-8 byte access against the
        // string's actual byte length (never a
        // caller-supplied length), trapping like
        // `buffer_get` out of bounds.
        let Some(Value::String(id)) = values.first() else {
            return Err(RunError::Internal("__byte_at needs a string".to_owned()));
        };
        let id = *id;
        let index = values
            .get(1)
            .and_then(|value| match value {
                Value::Int(value) => Some(*value),
                _ => None,
            })
            .ok_or_else(|| RunError::Internal("__byte_at needs an int index".to_owned()))?;
        let byte = match self.heap.get(&id) {
            Some(HeapObject::String(text)) => {
                let Some(byte_index) = usize::try_from(index).ok() else {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                };
                text.as_bytes().get(byte_index)
            }
            _ => {
                return Err(RunError::Internal("invalid string handle".to_owned()));
            }
        };
        let Some(byte) = byte.copied() else {
            return Err(self.trap(TrapKind::BoundsCheck, span));
        };
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::Int(i64::from(byte)))?;
        }
        Ok(())
    }

    // The newer builtin operations live in separate `#[inline(never)]`
    // helpers so their locals do not enlarge the recursive instruction
    // frame: deep ordinary function calls must keep their stack budget.

    #[inline(never)]
    fn exec_testing_assertion(
        &mut self,
        values: &[Value],
        span: SourceSpan,
        not_equal: bool,
    ) -> Result<(), RunError> {
        // Bundled `std.testing` assertions (ADR-027, P3.40): both
        // arguments were evaluated once into `values` in source order.
        // A mismatch first emits the actual/expected detail on stdout
        // (the native backend prints the identical line from
        // `yom_assert_int`), then traps as an ordinary assertion
        // failure at this call instruction's span — the caller's site.
        let Some(Value::Int(actual)) = values.first() else {
            return Err(RunError::Internal(
                "testing assertion needs an int actual value".to_owned(),
            ));
        };
        let Some(Value::Int(expected)) = values.get(1) else {
            return Err(RunError::Internal(
                "testing assertion needs an int expected value".to_owned(),
            ));
        };
        let (actual, expected) = (*actual, *expected);
        let failed = if not_equal {
            actual == expected
        } else {
            actual != expected
        };
        if failed {
            if not_equal {
                self.stdout.push_str(&format!(
                    "testing assertion failed: actual {actual}, \
                     expected different from {expected}\n"
                ));
            } else {
                self.stdout.push_str(&format!(
                    "testing assertion failed: actual {actual}, expected {expected}\n"
                ));
            }
            return Err(self.trap(TrapKind::AssertionFailed, span));
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_write_stream(
        &mut self,
        values: &[Value],
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        diagnostic: bool,
    ) -> Result<(), RunError> {
        let Some(Value::String(id)) = values.first() else {
            return Err(RunError::Internal("write needs a string".to_owned()));
        };
        let text = self.text_of(*id)?;
        if diagnostic {
            self.stderr.push_str(&text);
        } else {
            self.stdout.push_str(&text);
        }
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::Int(text.len() as i64))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_decode_utf8(
        &mut self,
        values: &[Value],
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
    ) -> Result<(), RunError> {
        let Some(Value::Buffer(id)) = values.first() else {
            return Err(RunError::Internal("expected byte buffer".to_owned()));
        };
        let Some(HeapObject::Buffer { bytes, .. }) = self.heap.get(id) else {
            return Err(RunError::Internal("invalid buffer handle".to_owned()));
        };
        let text = std::str::from_utf8(bytes).unwrap_or_default().to_owned();
        let id = self.allocate(HeapObject::String(text));
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::String(id))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_encode_utf8(
        &mut self,
        values: &[Value],
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        let Some(Value::String(id)) = values.first() else {
            return Err(RunError::Internal("expected UTF-8 string".to_owned()));
        };
        let bytes = self.text_of(*id)?.into_bytes();
        let capacity = if bytes.is_empty() {
            0
        } else {
            bytes
                .len()
                .max(8)
                .checked_next_power_of_two()
                .filter(|size| *size <= 1_000_000_000)
                .ok_or_else(|| self.trap(TrapKind::AllocationFailed, span))?
        };
        if capacity != 0 {
            self.allocations += 1;
        }
        let id = self.allocate(HeapObject::Buffer { bytes, capacity });
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::Buffer(id))?;
        }
        Ok(())
    }

    #[inline(never)]
    fn exec_string_slice(
        &mut self,
        values: &[Value],
        locals: &mut [Option<Value>],
        dest: Option<crate::ir::LocalId>,
        span: SourceSpan,
    ) -> Result<(), RunError> {
        // Trusted private operation (ADR-027): checked UTF-8
        // byte-range slice against the string's actual byte length
        // (never a caller-supplied length). Both offsets must be
        // in range and on scalar boundaries (a boundary is the
        // end of the text or a byte that is not a UTF-8
        // continuation byte 0x80..=0xBF), trapping like
        // `__byte_at` out of bounds otherwise.
        let Some(Value::String(id)) = values.first() else {
            return Err(RunError::Internal("__slice needs a string".to_owned()));
        };
        let id = *id;
        let int_arg = |index: usize, what: &str| -> Result<i64, RunError> {
            values
                .get(index)
                .and_then(|value| match value {
                    Value::Int(value) => Some(*value),
                    _ => None,
                })
                .ok_or_else(|| RunError::Internal(format!("__slice needs an int {what}")))
        };
        let start = int_arg(1, "start")?;
        let end = int_arg(2, "end")?;
        let sliced = match self.heap.get(&id) {
            Some(HeapObject::String(text)) => {
                let bytes = text.as_bytes();
                let (Some(start), Some(end)) =
                    (usize::try_from(start).ok(), usize::try_from(end).ok())
                else {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                };
                if start > end || end > bytes.len() {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                }
                let on_boundary = |offset: usize| {
                    offset == bytes.len() || !(0x80..=0xBF).contains(&bytes[offset])
                };
                if !on_boundary(start) || !on_boundary(end) {
                    return Err(self.trap(TrapKind::BoundsCheck, span));
                }
                text[start..end].to_owned()
            }
            _ => {
                return Err(RunError::Internal("invalid string handle".to_owned()));
            }
        };
        let new_id = self.allocate(HeapObject::String(sliced));
        if let Some(dest) = dest {
            Self::write_local(locals, dest, Value::String(new_id))?;
        }
        Ok(())
    }

    fn index_value(value: Value) -> Result<i128, RunError> {
        match value {
            Value::Int(value) => Ok(i128::from(value)),
            Value::Uint(value) => Ok(i128::from(value)),
            _ => Err(RunError::Internal("index is not an integer".to_owned())),
        }
    }

    fn unsigned_value(value: &Value) -> Option<u64> {
        match value {
            Value::Uint(value) => Some(*value),
            Value::Int(value) if *value >= 0 => Some(*value as u64),
            _ => None,
        }
    }

    fn exec_binary(
        &mut self,
        op: BinaryOp,
        operand_ty: Type,
        left: Value,
        right: Value,
        span: SourceSpan,
    ) -> Result<Value, RunError> {
        let Some(primitive) = operand_ty.as_primitive() else {
            return Err(RunError::Internal(
                "binary operand type is invalid".to_owned(),
            ));
        };
        if primitive == Primitive::String && op == BinaryOp::Add {
            let (Value::String(lhs_id), Value::String(rhs_id)) = (left, right) else {
                return Err(RunError::Internal(
                    "string concat operands are not strings".to_owned(),
                ));
            };
            let lhs = self.text_of(lhs_id)?;
            let rhs = self.text_of(rhs_id)?;
            let joined = format!("{lhs}{rhs}");
            let id = self.allocate(HeapObject::String(joined));
            return Ok(Value::String(id));
        }
        if op.is_comparison() {
            return self.exec_comparison(op, primitive, left, right);
        }
        if primitive.is_integer() {
            let lhs = match left {
                Value::Int(value) => i128::from(value),
                Value::Uint(value) => i128::from(value),
                _ => {
                    return Err(RunError::Internal(
                        "integer arithmetic operand is not an integer".to_owned(),
                    ));
                }
            };
            let rhs = match right {
                Value::Int(value) => i128::from(value),
                Value::Uint(value) => i128::from(value),
                _ => {
                    return Err(RunError::Internal(
                        "integer arithmetic operand is not an integer".to_owned(),
                    ));
                }
            };
            let arithmetic = match op {
                BinaryOp::Add => ArithmeticOp::Add,
                BinaryOp::Sub => ArithmeticOp::Sub,
                BinaryOp::Mul => ArithmeticOp::Mul,
                BinaryOp::Div => ArithmeticOp::Div,
                BinaryOp::Rem => ArithmeticOp::Rem,
                _ => {
                    return Err(RunError::Internal(
                        "unexpected comparison in arithmetic".to_owned(),
                    ));
                }
            };
            match checked_binary(primitive, arithmetic, lhs, rhs) {
                Ok(value) => {
                    if primitive.is_signed_integer() {
                        Ok(Value::Int(value as i64))
                    } else {
                        Ok(Value::Uint(value as u64))
                    }
                }
                Err(ArithmeticError::Overflow) => Err(self.trap(TrapKind::Overflow, span)),
                Err(ArithmeticError::DivideByZero) => Err(self.trap(TrapKind::DivideByZero, span)),
            }
        } else if primitive == Primitive::F32 {
            let (Value::F32(lhs), Value::F32(rhs)) = (left, right) else {
                return Err(RunError::Internal(
                    "f32 arithmetic operand is not f32".to_owned(),
                ));
            };
            match op {
                BinaryOp::Add => Ok(Value::F32(lhs + rhs)),
                BinaryOp::Sub => Ok(Value::F32(lhs - rhs)),
                BinaryOp::Mul => Ok(Value::F32(lhs * rhs)),
                BinaryOp::Div => {
                    if rhs == 0.0 {
                        Err(self.trap(TrapKind::DivideByZero, span))
                    } else {
                        Ok(Value::F32(lhs / rhs))
                    }
                }
                _ => Err(RunError::Internal(
                    "unsupported f32 arithmetic operator".to_owned(),
                )),
            }
        } else if matches!(primitive, Primitive::F64 | Primitive::Float) {
            let (Value::F64(lhs), Value::F64(rhs)) = (left, right) else {
                return Err(RunError::Internal(
                    "f64 arithmetic operand is not f64".to_owned(),
                ));
            };
            match op {
                BinaryOp::Add => Ok(Value::F64(lhs + rhs)),
                BinaryOp::Sub => Ok(Value::F64(lhs - rhs)),
                BinaryOp::Mul => Ok(Value::F64(lhs * rhs)),
                BinaryOp::Div => {
                    if rhs == 0.0 {
                        Err(self.trap(TrapKind::DivideByZero, span))
                    } else {
                        Ok(Value::F64(lhs / rhs))
                    }
                }
                _ => Err(RunError::Internal(
                    "unsupported f64 arithmetic operator".to_owned(),
                )),
            }
        } else {
            Err(RunError::Internal(format!(
                "arithmetic is invalid for `{operand_ty}`"
            )))
        }
    }

    fn exec_comparison(
        &self,
        op: BinaryOp,
        primitive: Primitive,
        left: Value,
        right: Value,
    ) -> Result<Value, RunError> {
        let result = match (primitive, left, right) {
            (Primitive::Bool, Value::Bool(lhs), Value::Bool(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                _ => {
                    return Err(RunError::Internal("ordering comparison on bool".to_owned()));
                }
            },
            (primitive, Value::Int(lhs), Value::Int(rhs)) if primitive.is_signed_integer() => {
                match op {
                    BinaryOp::Eq => lhs == rhs,
                    BinaryOp::Ne => lhs != rhs,
                    BinaryOp::Lt => lhs < rhs,
                    BinaryOp::Le => lhs <= rhs,
                    BinaryOp::Gt => lhs > rhs,
                    BinaryOp::Ge => lhs >= rhs,
                    _ => return Err(RunError::Internal("bad integer comparison".to_owned())),
                }
            }
            (primitive, Value::Uint(lhs), Value::Uint(rhs)) if primitive.is_unsigned_integer() => {
                match op {
                    BinaryOp::Eq => lhs == rhs,
                    BinaryOp::Ne => lhs != rhs,
                    BinaryOp::Lt => lhs < rhs,
                    BinaryOp::Le => lhs <= rhs,
                    BinaryOp::Gt => lhs > rhs,
                    BinaryOp::Ge => lhs >= rhs,
                    _ => return Err(RunError::Internal("bad integer comparison".to_owned())),
                }
            }
            (Primitive::F32, Value::F32(lhs), Value::F32(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                BinaryOp::Lt => lhs < rhs,
                BinaryOp::Le => lhs <= rhs,
                BinaryOp::Gt => lhs > rhs,
                BinaryOp::Ge => lhs >= rhs,
                _ => return Err(RunError::Internal("bad float comparison".to_owned())),
            },
            (Primitive::F64 | Primitive::Float, Value::F64(lhs), Value::F64(rhs)) => match op {
                BinaryOp::Eq => lhs == rhs,
                BinaryOp::Ne => lhs != rhs,
                BinaryOp::Lt => lhs < rhs,
                BinaryOp::Le => lhs <= rhs,
                BinaryOp::Gt => lhs > rhs,
                BinaryOp::Ge => lhs >= rhs,
                _ => return Err(RunError::Internal("bad float comparison".to_owned())),
            },
            (Primitive::String, Value::String(lhs), Value::String(rhs)) => {
                let lhs = self.text_of(lhs)?;
                let rhs = self.text_of(rhs)?;
                match op {
                    BinaryOp::Eq => lhs == rhs,
                    BinaryOp::Ne => lhs != rhs,
                    BinaryOp::Lt => lhs < rhs,
                    BinaryOp::Le => lhs <= rhs,
                    BinaryOp::Gt => lhs > rhs,
                    BinaryOp::Ge => lhs >= rhs,
                    _ => {
                        return Err(RunError::Internal(
                            "ordering comparison on string".to_owned(),
                        ));
                    }
                }
            }
            _ => {
                return Err(RunError::Internal(format!(
                    "comparison operand mismatch for `{primitive}`"
                )));
            }
        };
        Ok(Value::Bool(result))
    }
}

#[cfg(test)]
mod tests {
    use super::{DetailMode, HeapObject, RunError, Runner, Value};
    use crate::ir::{
        BasicBlock, CallTarget, Instruction, InstructionKind, LocalId, MirEnum, MirEnumField,
        MirFunction, MirLocal, MirModule, MirStruct, MirVariant, Operand, ParamMode, Terminator,
        TerminatorKind,
    };
    use std::ffi::OsString;
    use yom_resolve::SymbolId;
    use yom_source::{SourceId, SourceSpan};
    use yom_types::{
        CollectionInfo, CollectionKind, CollectionOp, ConstValue, EnvOp, Layout, Primitive, Type,
    };

    fn empty_module() -> MirModule {
        MirModule {
            structs: Vec::new(),
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    fn make_runner<'m>(module: &'m MirModule, arguments: &[OsString]) -> Runner<'m, 'static> {
        Runner::with_input(
            module,
            1000,
            16,
            Box::new(std::io::empty()),
            DetailMode::Off,
            arguments,
        )
    }

    fn make_runner_with_environment<'m>(
        module: &'m MirModule,
        arguments: &[OsString],
        environment: &[(OsString, OsString)],
    ) -> Runner<'m, 'static> {
        Runner::with_input_and_environment(
            module,
            1000,
            16,
            Box::new(std::io::empty()),
            DetailMode::Off,
            arguments,
            environment,
        )
    }

    fn env_span() -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
    }

    const ENV_RESULT_SYMBOL: usize = 90;
    const ENV_ERROR_SYMBOL: usize = 91;
    const ENV_OPTION_SYMBOL: usize = 92;
    const FILE_ERROR_SYMBOL: usize = 93;
    const READ_RESULT_SYMBOL: usize = 94;
    const WRITE_RESULT_SYMBOL: usize = 95;
    const GET_RESULT_SYMBOL: usize = 96;
    const PROCESS_ERROR_SYMBOL: usize = 97;
    const TERMINATION_SYMBOL: usize = 98;
    const PROCESS_RUN_RESULT_SYMBOL: usize = 99;
    const PROCESS_CHILD_SPAWN_RESULT_SYMBOL: usize = 120;
    const PROCESS_CHILD_PUMP_RESULT_SYMBOL: usize = 121;
    const PROCESS_CHILD_CLOSE_RESULT_SYMBOL: usize = 122;
    const PROCESS_CHILD_FINISH_RESULT_SYMBOL: usize = 123;

    fn env_variant(name: &str, discriminant: u32, payload: &[Type]) -> MirVariant {
        MirVariant {
            name: name.to_owned(),
            discriminant,
            payload: payload
                .iter()
                .enumerate()
                .map(|(index, ty)| MirEnumField {
                    ty: *ty,
                    offset: 8 + index * 8,
                })
                .collect(),
        }
    }

    /// Hand-built enum metadata with the exact checkpoint shapes:
    /// `Result[Arguments, EnvError]` (Ok 0 / Err 1, `EnvError.InvalidText`
    /// at tag 1), `Option[string]` (None 0 / Some 1), and the
    /// lookup/filesystem shapes `Result[Option[string], EnvError]`,
    /// `Result[string, FileError]` (unit error tags 0-5) and
    /// `Result[void, FileError]` (unit `Ok`), plus the process
    /// shapes `Result[ProcessOutput, ProcessError]` (unit error
    /// tags 0-4) and `Termination` (`Exited`/`Signaled` int).
    fn env_module() -> MirModule {
        MirModule {
            structs: Vec::new(),
            enums: vec![
                MirEnum {
                    symbol: SymbolId::from_index(ENV_RESULT_SYMBOL),
                    name: "Result".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[Type::Arguments]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(ENV_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(ENV_ERROR_SYMBOL),
                    name: "EnvError".to_owned(),
                    variants: vec![
                        env_variant("InvalidName", 0, &[]),
                        env_variant("InvalidText", 1, &[]),
                        env_variant("Io", 2, &[]),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 8, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(ENV_OPTION_SYMBOL),
                    name: "Option".to_owned(),
                    variants: vec![
                        env_variant("None", 0, &[]),
                        env_variant("Some", 1, &[Type::primitive(Primitive::String)]),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(FILE_ERROR_SYMBOL),
                    name: "FileError".to_owned(),
                    variants: vec![
                        env_variant("InvalidPath", 0, &[]),
                        env_variant("NotFound", 1, &[]),
                        env_variant("PermissionDenied", 2, &[]),
                        env_variant("InvalidText", 3, &[]),
                        env_variant("TooLarge", 4, &[]),
                        env_variant("Io", 5, &[]),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 8, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(READ_RESULT_SYMBOL),
                    name: "Result[string, FileError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[Type::primitive(Primitive::String)]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(FILE_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(WRITE_RESULT_SYMBOL),
                    name: "Result[void, FileError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(FILE_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(GET_RESULT_SYMBOL),
                    name: "Result[Option[string], EnvError]".to_owned(),
                    variants: vec![
                        env_variant(
                            "Ok",
                            0,
                            &[Type::Enum(SymbolId::from_index(ENV_OPTION_SYMBOL))],
                        ),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(ENV_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_ERROR_SYMBOL),
                    name: "ProcessError".to_owned(),
                    variants: vec![
                        env_variant("InvalidPath", 0, &[]),
                        env_variant("InvalidArgument", 1, &[]),
                        env_variant("Launch", 2, &[]),
                        env_variant("Capture", 3, &[]),
                        env_variant("Wait", 4, &[]),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 8, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(TERMINATION_SYMBOL),
                    name: "Termination".to_owned(),
                    variants: vec![
                        env_variant("Exited", 0, &[Type::int()]),
                        env_variant("Signaled", 1, &[Type::int()]),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_RUN_RESULT_SYMBOL),
                    name: "Result[ProcessOutput, ProcessError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[Type::ProcessOutput]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(PROCESS_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_CHILD_SPAWN_RESULT_SYMBOL),
                    name: "Result[Child, ProcessError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[Type::Child]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(PROCESS_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_CHILD_PUMP_RESULT_SYMBOL),
                    name: "Result[int, ProcessError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[Type::int()]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(PROCESS_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_CHILD_CLOSE_RESULT_SYMBOL),
                    name: "Result[void, ProcessError]".to_owned(),
                    variants: vec![
                        env_variant("Ok", 0, &[]),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(PROCESS_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                MirEnum {
                    symbol: SymbolId::from_index(PROCESS_CHILD_FINISH_RESULT_SYMBOL),
                    name: "Result[Termination, ProcessError]".to_owned(),
                    variants: vec![
                        env_variant(
                            "Ok",
                            0,
                            &[Type::Enum(SymbolId::from_index(TERMINATION_SYMBOL))],
                        ),
                        env_variant(
                            "Err",
                            1,
                            &[Type::Enum(SymbolId::from_index(PROCESS_ERROR_SYMBOL))],
                        ),
                    ],
                    copyable: true,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
            ],
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    fn env_local(ty: Type) -> MirLocal {
        MirLocal {
            ty,
            name: "local".to_owned(),
            span: Some(env_span()),
            mutable: true,
            is_param: false,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        }
    }

    fn env_function(locals: Vec<MirLocal>) -> MirFunction {
        MirFunction {
            symbol: Some(SymbolId::from_index(0)),
            name: "main".to_owned(),
            params: Vec::new(),
            locals,
            blocks: vec![BasicBlock {
                instructions: Vec::new(),
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: env_span(),
                },
                span: env_span(),
            }],
            return_type: Type::void(),
            span: env_span(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        }
    }

    fn env_call(
        runner: &mut Runner<'_, '_>,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        dest: Option<usize>,
        op: EnvOp,
        args: Vec<Operand>,
    ) -> Result<(), RunError> {
        let instruction = Instruction {
            kind: InstructionKind::Call {
                dest: dest.map(LocalId::from_index),
                target: CallTarget::Env(op),
                args,
            },
            span: env_span(),
        };
        runner.exec_instruction(function, locals, &instruction)
    }

    fn heap_enum(runner: &Runner<'_, '_>, value: &Value) -> (usize, Vec<Value>) {
        let Value::Enum { id, .. } = value else {
            panic!("expected an enum value, got {value:?}");
        };
        let id = *id;
        match runner.heap.get(&id) {
            Some(HeapObject::Enum {
                variant_index,
                fields,
            }) => (*variant_index, fields.clone()),
            _ => panic!("enum handle {id} is missing"),
        }
    }

    fn arguments_entries(runner: &Runner<'_, '_>, value: &Value) -> Vec<String> {
        let Value::Arguments(id) = value else {
            panic!("expected an arguments value, got {value:?}");
        };
        match runner.heap.get(id) {
            Some(HeapObject::Arguments { entries }) => entries.clone(),
            _ => panic!("arguments handle {id} is missing"),
        }
    }

    /// Extracts the sentinel-framed segment a `process.rs` test
    /// child wrote to one stream (the harness adds its own lines
    /// around the frame on stdout).
    fn framed_segment(bytes: &[u8]) -> &[u8] {
        use super::process::{CHILD_BEGIN, CHILD_END};

        let start = bytes
            .windows(CHILD_BEGIN.len())
            .position(|window| window == CHILD_BEGIN)
            .expect("begin sentinel present")
            + CHILD_BEGIN.len();
        let end = start
            + bytes[start..]
                .windows(CHILD_END.len())
                .position(|window| window == CHILD_END)
                .expect("end sentinel present");
        &bytes[start..end]
    }

    fn decode_echo_segment(payload: &[u8]) -> Vec<Vec<u8>> {
        let count = u32::from_le_bytes(payload[0..4].try_into().expect("count prefix"));
        let mut cursor = 4;
        let mut decoded = Vec::new();
        for _ in 0..count {
            let len_bytes: [u8; 4] = payload[cursor..cursor + 4].try_into().expect("len prefix");
            let len = u32::from_le_bytes(len_bytes) as usize;
            cursor += 4;
            decoded.push(payload[cursor..cursor + len].to_vec());
            cursor += len;
        }
        assert_eq!(cursor, payload.len());
        decoded
    }

    fn buffer_bytes(runner: &Runner<'_, '_>, value: &Value) -> Vec<u8> {
        let Value::Buffer(id) = value else {
            panic!("expected a buffer value, got {value:?}");
        };
        match runner.heap.get(id) {
            Some(HeapObject::Buffer { bytes, .. }) => bytes.clone(),
            _ => panic!("buffer handle {id} is missing"),
        }
    }

    fn set_string_local(
        runner: &mut Runner<'_, '_>,
        locals: &mut [Option<Value>],
        index: usize,
        text: &str,
    ) -> u64 {
        let id = runner.allocate(HeapObject::String(text.to_owned()));
        locals[index] = Some(Value::String(id));
        id
    }

    fn take_local(locals: &mut [Option<Value>], index: usize) -> Value {
        locals
            .get_mut(index)
            .and_then(|slot| slot.take())
            .unwrap_or_else(|| panic!("local {index} is empty"))
    }

    #[test]
    fn raw_string_constants_are_an_internal_error_not_uninit() {
        // Defensive only: the verifier rejects raw string constants, so
        // verified MIR never reaches this path (P2.26/R3). The interpreter
        // must still fail loudly instead of inventing an uninitialized
        // value for a static string handle.
        match Value::from_const(&ConstValue::String("hi".to_owned())) {
            Err(RunError::Internal(message)) => {
                assert!(message.contains("raw string constant"), "{message}");
            }
            _ => panic!("expected internal error for raw string constant"),
        }
        assert!(matches!(
            Value::from_const(&ConstValue::Int(3)),
            Ok(Value::Int(3))
        ));
    }

    #[test]
    fn sealed_arguments_clone_is_independent_and_balanced() {
        let module = empty_module();
        let injected = ["a b", "", "雪"].map(String::from);
        let mut runner = make_runner(&module, &[]);
        let Value::Arguments(snapshot) = runner.allocate_arguments(injected.to_vec()) else {
            panic!("expected arguments");
        };
        assert_eq!(runner.allocations, 5);

        let cloned = runner
            .clone_value(&Value::Arguments(snapshot))
            .expect("arguments clone");
        let Value::Arguments(clone_id) = cloned else {
            panic!("clone must stay an arguments owner");
        };
        assert_ne!(clone_id, snapshot);
        assert_eq!(runner.allocations, 10);

        // Growing the clone's storage leaves the original untouched.
        match runner.heap.get_mut(&clone_id) {
            Some(HeapObject::Arguments { entries }) => entries[0].push('!'),
            _ => panic!("cloned arguments object missing"),
        }
        match runner.heap.get(&snapshot) {
            Some(HeapObject::Arguments { entries }) => {
                assert_eq!(entries.as_slice(), injected.as_slice())
            }
            _ => panic!("snapshot object missing"),
        }

        // The clone stays fully valid after the original is dropped.
        runner
            .drop_value(Value::Arguments(snapshot))
            .expect("drop original");
        assert_eq!(runner.deallocations, 5);
        match runner.heap.get(&clone_id) {
            Some(HeapObject::Arguments { entries }) => {
                assert_eq!(entries.len(), 3);
                assert_eq!(entries[0], "a b!");
                assert_eq!(entries[2], "雪");
            }
            _ => panic!("cloned arguments object missing"),
        }
        runner
            .drop_value(Value::Arguments(clone_id))
            .expect("drop clone");
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
        // A second drop of the retired owner is an internal error, not a double free.
        assert!(matches!(
            runner.drop_value(Value::Arguments(clone_id)),
            Err(RunError::Internal(_))
        ));
    }

    #[test]
    fn arguments_clone_counts_native_array_replacements() {
        let module = empty_module();
        for (len, allocated, retired) in [
            (0, 1, 0),
            (1, 3, 0),
            (4, 6, 0),
            (5, 8, 1),
            (8, 11, 1),
            (9, 13, 2),
        ] {
            let mut runner = make_runner(&module, &[]);
            let original = runner.allocate_arguments(vec![String::new(); len]);
            let copy = runner.clone_value(&original).unwrap();
            assert_eq!(runner.allocations, 2 * allocated);
            assert_eq!(runner.deallocations, 2 * retired);
            runner.drop_value(original).unwrap();
            assert_eq!(
                runner.allocations - runner.deallocations,
                allocated - retired
            );
            runner.drop_value(copy).unwrap();
            assert_eq!(runner.allocations, runner.deallocations);
        }
    }

    #[test]
    fn sealed_arguments_default_and_invalid_injections() {
        let module = empty_module();
        // The default injection is empty and allocates nothing.
        let defaulted = make_runner(&module, &[]);
        assert!(defaulted.startup_arguments.is_empty());
        assert_eq!(defaulted.allocations, 0);

        // Invalid native units are captured undecoded: startup never
        // rejects them, and release still balances.
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![0xff, 0xfe])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0xd800, 65])
        };
        let mut runner = make_runner(&module, std::slice::from_ref(&invalid));
        assert_eq!(runner.startup_arguments, [invalid]);
        assert_eq!(runner.allocations, 2);
        runner.release_startup_arguments();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn sealed_process_output_clone_is_independent_and_balanced() {
        let module = empty_module();
        let mut runner = make_runner(&module, &[]);
        let Value::ProcessOutput(original) =
            runner.allocate_process_output(vec![0, 1, 2], Vec::new(), true, 9)
        else {
            panic!("expected process output");
        };
        // Output, both buffer headers and the non-empty stdout capacity.
        assert_eq!(runner.allocations, 4);

        let cloned = runner
            .clone_value(&Value::ProcessOutput(original))
            .expect("process output clone");
        let Value::ProcessOutput(clone_id) = cloned else {
            panic!("clone must stay a process output owner");
        };
        assert_ne!(clone_id, original);
        assert_eq!(runner.allocations, 8);

        // Appending to the clone's stdout leaves the original bytes intact.
        match runner.heap.get_mut(&clone_id) {
            Some(HeapObject::ProcessOutput { stdout, .. }) => stdout.push(3),
            _ => panic!("cloned process output object missing"),
        }
        match runner.heap.get(&original) {
            Some(HeapObject::ProcessOutput { stdout, .. }) => {
                assert_eq!(stdout.as_slice(), [0, 1, 2].as_slice())
            }
            _ => panic!("original process output object missing"),
        }

        // The clone keeps its bytes and termination record after the
        // original is dropped.
        runner
            .drop_value(Value::ProcessOutput(original))
            .expect("drop original");
        assert_eq!(runner.deallocations, 4);
        match runner.heap.get(&clone_id) {
            Some(HeapObject::ProcessOutput {
                stdout,
                stderr,
                signaled,
                code,
            }) => {
                assert_eq!(stdout.as_slice(), [0, 1, 2, 3].as_slice());
                assert!(stderr.is_empty());
                assert!(*signaled);
                assert_eq!(*code, 9);
            }
            _ => panic!("cloned process output object missing"),
        }
        runner
            .drop_value(Value::ProcessOutput(clone_id))
            .expect("drop clone");
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());

        // Exit statuses above the byte range are lossless records,
        // and empty streams own no capacity allocation.
        let exited = runner.allocate_process_output(Vec::new(), Vec::new(), false, 2_147_483_648);
        assert_eq!(runner.allocations, runner.deallocations + 3);
        let cloned = runner.clone_value(&exited).expect("process output clone");
        assert_eq!(runner.allocations, runner.deallocations + 6);
        runner.drop_value(exited).expect("drop original");
        runner.drop_value(cloned).expect("drop clone");
        let both = runner.allocate_process_output(vec![0], vec![1], false, 0);
        let cloned = runner.clone_value(&both).unwrap();
        assert_eq!(runner.allocations, runner.deallocations + 10);
        runner.drop_value(both).unwrap();
        runner.drop_value(cloned).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    fn assert_internal(result: Result<(), RunError>, needle: &str) {
        match result {
            Err(RunError::Internal(message)) => {
                assert!(
                    message.contains(needle),
                    "expected {needle:?} in {message:?}"
                )
            }
            other => panic!("expected internal error containing {needle:?}, got {other:?}"),
        }
    }

    #[test]
    fn env_args_materializes_the_injected_snapshot_in_order() {
        let module = env_module();
        let injected: Vec<OsString> = ["", "a b", "雪", "--flag"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let mut runner = make_runner(&module, &injected);
        // Startup snapshot: one container plus one unit per argument.
        assert_eq!(runner.allocations, 5);
        let result_ty = Type::Enum(SymbolId::from_index(ENV_RESULT_SYMBOL));
        let function = env_function(vec![env_local(result_ty), env_local(result_ty)]);
        let mut locals: Vec<Option<Value>> = vec![None, None];

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::Args,
            vec![],
        )
        .expect("args materializes the snapshot");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        assert_eq!(fields.len(), 1);
        let expected: Vec<String> = ["", "a b", "雪", "--flag"]
            .iter()
            .map(|text| text.to_string())
            .collect();
        assert_eq!(arguments_entries(&runner, &fields[0]), expected);
        // Four entry strings + one slot array + container + Result shell.
        assert_eq!(runner.allocations, 12);
        assert_eq!(runner.deallocations, 0);

        // A repeated call preserves the raw units and observes an
        // independent snapshot.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::Args,
            vec![],
        )
        .expect("repeated args call");
        assert_eq!(runner.allocations, 19);
        assert_eq!(runner.startup_arguments, injected);
        let Some(Value::Arguments(first_id)) = fields.first() else {
            panic!("Ok payload must be an arguments owner");
        };
        let first_id = *first_id;
        match runner.heap.get_mut(&first_id) {
            Some(HeapObject::Arguments { entries }) => entries[0].push('!'),
            _ => panic!("first arguments object missing"),
        }
        let (_, second_fields) = heap_enum(&runner, locals[1].as_ref().expect("second result"));
        assert_eq!(arguments_entries(&runner, &second_fields[0]), expected);

        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        runner.release_startup_arguments();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_empty_injection_and_empty_args_are_ok_and_empty() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        assert_eq!(
            runner.allocations, 0,
            "empty injection allocates no snapshot"
        );
        let result_ty = Type::Enum(SymbolId::from_index(ENV_RESULT_SYMBOL));
        let function = env_function(vec![env_local(result_ty), env_local(Type::Arguments)]);
        let mut locals: Vec<Option<Value>> = vec![None, None];

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::Args,
            vec![],
        )
        .expect("empty injection is Ok, not InvalidText");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        assert!(arguments_entries(&runner, &fields[0]).is_empty());
        // Empty container + Result shell; no entry or array allocation.
        assert_eq!(runner.allocations, 2);

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::EmptyArgs,
            vec![],
        )
        .expect("empty_args");
        assert!(arguments_entries(&runner, locals[1].as_ref().expect("empty list")).is_empty());
        assert_eq!(runner.allocations, 3);

        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_args_invalid_snapshot_is_invalid_text_without_partial_allocations() {
        let module = env_module();
        let result_ty = Type::Enum(SymbolId::from_index(ENV_RESULT_SYMBOL));
        // Invalid text in the first, middle and last positions all
        // yield exactly Err(EnvError.InvalidText), on repeated reads.
        for position in 0..3 {
            #[cfg(unix)]
            let invalid = {
                use std::os::unix::ffi::OsStringExt;
                OsString::from_vec(vec![0xff])
            };
            #[cfg(windows)]
            let invalid = {
                use std::os::windows::ffi::OsStringExt;
                OsString::from_wide(&[0xd800, 65])
            };
            #[cfg(not(any(unix, windows)))]
            let invalid = OsString::from("a\u{0}b");
            let mut units = vec![OsString::from("ok"), OsString::from("later")];
            units.insert(position, invalid);
            let mut runner = make_runner(&module, &units);
            assert_eq!(
                runner.allocations, 4,
                "startup snapshot at position {position}"
            );
            let function = env_function(vec![env_local(result_ty), env_local(result_ty)]);
            let mut locals: Vec<Option<Value>> = vec![None, None];

            for dest in [0usize, 1] {
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(dest),
                    EnvOp::Args,
                    vec![],
                )
                .expect("invalid snapshot still returns a Result");
                let (variant, fields) = heap_enum(&runner, locals[dest].as_ref().expect("result"));
                assert_eq!(variant, 1, "Err at position {position}");
                let (error_variant, _) = heap_enum(&runner, &fields[0]);
                assert_eq!(
                    error_variant, 1,
                    "EnvError.InvalidText at position {position}"
                );
                assert!(
                    runner
                        .heap
                        .values()
                        .all(|object| !matches!(object, HeapObject::Arguments { .. })),
                    "no partial arguments list at position {position}"
                );
            }
            // Startup (4) plus two EnvError/Result shell pairs.
            assert_eq!(runner.allocations, 8);
            assert_eq!(runner.deallocations, 0);
            assert_eq!(runner.startup_arguments, units, "raw units preserved");

            runner.drop_value(take_local(&mut locals, 0)).unwrap();
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            runner.release_startup_arguments();
            assert_eq!(runner.allocations, runner.deallocations);
            assert!(runner.heap.is_empty());
        }

        // An embedded NUL is invalid text too, even when the native
        // unit decodes (only reachable through injection).
        let mut runner = make_runner(&module, &[OsString::from("a\0b")]);
        let function = env_function(vec![env_local(result_ty)]);
        let mut locals: Vec<Option<Value>> = vec![None];
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::Args,
            vec![],
        )
        .expect("NUL snapshot still returns a Result");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 1, "Err");
        assert_eq!(heap_enum(&runner, &fields[0]).0, 1, "EnvError.InvalidText");
        assert_eq!(runner.allocations, 4);
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.release_startup_arguments();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_append_transfers_the_string_and_counts_growth() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::Arguments),
            env_local(Type::primitive(Primitive::String)),
        ]);
        let Value::Arguments(list_id) = runner.allocate_arguments(Vec::new()) else {
            panic!("expected an arguments owner");
        };
        let mut locals: Vec<Option<Value>> = vec![Some(Value::Arguments(list_id)), None];
        assert_eq!(runner.allocations, 1, "empty container only");

        let texts = ["", "b", "c", "d", "e", "f", "g", "h", "i"];
        for (position, text) in texts.iter().enumerate() {
            let string_id = runner.allocate(HeapObject::String(text.to_string()));
            locals[1] = Some(Value::String(string_id));
            env_call(
                &mut runner,
                &function,
                &mut locals,
                None,
                EnvOp::Append,
                vec![
                    Operand::Local(LocalId::from_index(0)),
                    Operand::Local(LocalId::from_index(1)),
                ],
            )
            .unwrap_or_else(|error| panic!("append {position} failed: {error:?}"));
            assert!(locals[1].is_none(), "take operand retired at {position}");
            assert!(
                !runner.heap.contains_key(&string_id),
                "string heap object transferred at {position}"
            );
            assert!(
                matches!(locals[0].as_ref(), Some(Value::Arguments(id)) if *id == list_id),
                "list mutated in place at {position}"
            );
            // Growth boundaries: first append allocates four slots;
            // the fifth and ninth retire and replace the full array.
            match (position, runner.allocations, runner.deallocations) {
                (0, allocations, deallocations) => assert_eq!((allocations, deallocations), (3, 0)),
                (3, allocations, deallocations) => assert_eq!((allocations, deallocations), (6, 0)),
                (4, allocations, deallocations) => assert_eq!((allocations, deallocations), (8, 1)),
                (7, allocations, deallocations) => {
                    assert_eq!((allocations, deallocations), (11, 1))
                }
                (8, allocations, deallocations) => {
                    assert_eq!((allocations, deallocations), (13, 2))
                }
                _ => {}
            }
        }
        assert_eq!(
            arguments_entries(&runner, &Value::Arguments(list_id)),
            texts
                .iter()
                .map(|text| text.to_string())
                .collect::<Vec<_>>()
        );

        // Transferred strings are freed only when the list drops:
        // nine entries + container + final array, balancing every
        // growth allocation above.
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_count_and_at_copy_only_on_hit() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let option_ty = Type::Enum(SymbolId::from_index(ENV_OPTION_SYMBOL));
        let function = env_function(vec![
            env_local(Type::Arguments),
            env_local(Type::int()),
            env_local(option_ty),
            env_local(option_ty),
            env_local(option_ty),
            env_local(option_ty),
        ]);
        let list =
            runner.allocate_arguments(vec![String::new(), "a b".to_owned(), "雪".to_owned()]);
        let mut locals: Vec<Option<Value>> = vec![Some(list), None, None, None, None, None];
        assert_eq!(runner.allocations, 5);

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::Count,
            vec![Operand::Local(LocalId::from_index(0))],
        )
        .expect("count");
        assert_eq!(locals[1], Some(Value::Int(3)));
        assert_eq!(runner.allocations, 5, "count allocates nothing");
        assert!(locals[0].is_some(), "read operand stays live");

        for (dest, index, allocations) in [(2usize, -1i64, 6u64), (3, 3, 7)] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(dest),
                EnvOp::At,
                vec![
                    Operand::Local(LocalId::from_index(0)),
                    Operand::Const(ConstValue::Int(index)),
                ],
            )
            .expect("at out of range is None, never a trap");
            let (variant, fields) = heap_enum(&runner, locals[dest].as_ref().expect("option"));
            assert_eq!(variant, 0, "None for index {index}");
            assert!(fields.is_empty());
            assert_eq!(
                runner.allocations, allocations,
                "miss allocates only the shell"
            );
        }

        for (dest, index, expected) in [(4usize, 0i64, ""), (5, 2, "雪")] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(dest),
                EnvOp::At,
                vec![
                    Operand::Local(LocalId::from_index(0)),
                    Operand::Const(ConstValue::Int(index)),
                ],
            )
            .expect("at hit");
            let (variant, fields) = heap_enum(&runner, locals[dest].as_ref().expect("option"));
            assert_eq!(variant, 1, "Some for index {index}");
            assert_eq!(fields.len(), 1);
            let Some(Value::String(string_id)) = fields.first() else {
                panic!("Some payload must be a string");
            };
            let string_id = *string_id;
            assert_eq!(runner.text_of(string_id).unwrap(), expected);
        }
        assert_eq!(runner.allocations, 11, "each hit adds a string and a shell");

        // The hit string outlives the list it was copied from.
        let hit = heap_enum(&runner, locals[4].as_ref().expect("hit"))
            .1
            .first()
            .cloned()
            .expect("hit payload");
        let Value::String(hit_id) = hit else {
            panic!("Some payload must be a string");
        };
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        assert_eq!(runner.text_of(hit_id).unwrap(), "");
        assert!(locals[5].is_some(), "read operands stay live");

        for index in [2usize, 3, 4, 5] {
            runner.drop_value(take_local(&mut locals, index)).unwrap();
        }
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_ops_reject_bad_arity_destination_and_owner() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let result_ty = Type::Enum(SymbolId::from_index(ENV_RESULT_SYMBOL));
        let option_ty = Type::Enum(SymbolId::from_index(ENV_OPTION_SYMBOL));
        let function = env_function(vec![
            env_local(result_ty),
            env_local(Type::Arguments),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::int()),
            env_local(option_ty),
            env_local(Type::ProcessOutput),
        ]);
        let list = runner.allocate_arguments(Vec::new());
        let string_id = runner.allocate(HeapObject::String("x".to_owned()));
        let process = runner.allocate_process_output(Vec::new(), Vec::new(), false, 0);
        let mut locals: Vec<Option<Value>> = vec![
            None,
            Some(list),
            Some(Value::String(string_id)),
            None,
            None,
            Some(process),
        ];
        let baseline = runner.allocations;
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                None,
                EnvOp::Args,
                vec![],
            ),
            "no destination",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::Args,
                vec![local(1)],
            ),
            "expects 0 argument",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::EmptyArgs,
                vec![],
            ),
            "is not Arguments",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::Count,
                vec![local(5)],
            ),
            "needs an arguments list",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                None,
                EnvOp::Count,
                vec![local(1)],
            ),
            "no destination",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(4),
                EnvOp::At,
                vec![local(1), local(2)],
            ),
            "needs an int index",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::Append,
                vec![local(1), local(2)],
            ),
            "takes no destination",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                None,
                EnvOp::Append,
                vec![local(1), Operand::Const(ConstValue::Int(3))],
            ),
            "needs a string",
        );

        // Every rejection left the heap and locals untouched.
        assert_eq!(runner.allocations, baseline);
        assert_eq!(runner.deallocations, 0);
        assert!(matches!(locals[2].as_ref(), Some(Value::String(id)) if *id == string_id));
        assert!(arguments_entries(&runner, locals[1].as_ref().expect("list")).is_empty());

        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        runner.drop_value(take_local(&mut locals, 5)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn env_get_present_empty_absent_invalid_name_and_invalid_text() {
        assert_eq!(EnvOp::ALL.len(), 38);
        for op in [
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
            EnvOp::ProcessRunWithLimit,
            EnvOp::ProcessRunStreamed,
            EnvOp::ProcessStdout,
            EnvOp::ProcessStderr,
            EnvOp::ProcessStatus,
        ] {
            assert!(EnvOp::ALL.contains(&op), "EnvOp::ALL contains {op:?}");
        }
        let module = env_module();
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'a', 0xFF])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x0061, 0xD800])
        };
        #[cfg(not(any(unix, windows)))]
        let invalid = OsString::from("a\u{0}b");
        let environment = vec![
            (OsString::from("YOM_TEST_VALUE"), OsString::from("")),
            (OsString::from("YOM_TEST_NATIVE"), invalid),
        ];
        let mut runner = make_runner_with_environment(&module, &[], &environment);
        assert_eq!(
            runner.allocations, 0,
            "the injected snapshot is untracked host input"
        );
        let get_result_ty = Type::Enum(SymbolId::from_index(GET_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(get_result_ty),
            env_local(Type::primitive(Primitive::String)),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None];
        let name_arg = || vec![Operand::Local(LocalId::from_index(1))];

        // Present but empty is `Ok(Some(""))`: string, Option shell
        // and Result shell over the name string allocation.
        set_string_local(&mut runner, &mut locals, 1, "YOM_TEST_VALUE");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::Get,
            name_arg(),
        )
        .expect("present lookup");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        let (option_variant, option_fields) = heap_enum(&runner, &fields[0]);
        assert_eq!(option_variant, 1, "Some");
        let Some(Value::String(string_id)) = option_fields.first() else {
            panic!("Some payload must be a string");
        };
        assert_eq!(runner.text_of(*string_id).unwrap(), "");
        assert_eq!(runner.allocations, 4, "name plus string/Option/Result");
        assert!(locals[1].is_some(), "read operand stays live");
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);

        // Absent is `Ok(None)`: only the two shells are allocated.
        set_string_local(&mut runner, &mut locals, 1, "YOM_TEST_NEVER_SET_7F3A");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::Get,
            name_arg(),
        )
        .expect("absent lookup");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        let (option_variant, option_fields) = heap_enum(&runner, &fields[0]);
        assert_eq!(option_variant, 0, "None");
        assert!(option_fields.is_empty());
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);

        // Invalid names and invalid native text are typed errors.
        for (name, error_variant) in [("A=B", 0usize), ("", 0), ("YOM_TEST_NATIVE", 1)] {
            set_string_local(&mut runner, &mut locals, 1, name);
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::Get,
                name_arg(),
            )
            .unwrap_or_else(|error| panic!("lookup {name:?} failed: {error:?}"));
            let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
            assert_eq!(variant, 1, "Err for {name:?}");
            assert_eq!(
                heap_enum(&runner, &fields[0]).0,
                error_variant,
                "EnvError tag for {name:?}"
            );
            runner.drop_value(take_local(&mut locals, 0)).unwrap();
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            assert_eq!(runner.allocations, runner.deallocations);
        }
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn fs_read_text_and_write_text_round_trip_on_the_real_filesystem() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("yom-interpret-fs-{}-{counter}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let path_text =
            |path: &std::path::Path| path.to_str().expect("temp path is text").to_owned();

        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let write_result_ty = Type::Enum(SymbolId::from_index(WRITE_RESULT_SYMBOL));
        let read_result_ty = Type::Enum(SymbolId::from_index(READ_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(write_result_ty),
            env_local(read_result_ty),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::primitive(Primitive::String)),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None, None];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        // Write creates/truncates and reports unit `Ok(())`.
        let file = dir.join("settings.txt");
        let text = "first\r\n雪 second\r\n";
        set_string_local(&mut runner, &mut locals, 2, &path_text(&file));
        set_string_local(&mut runner, &mut locals, 3, text);
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::WriteText,
            vec![local(2), local(3)],
        )
        .expect("write succeeds");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("write result"));
        assert_eq!((variant, fields.len()), (0, 0), "unit Ok");
        assert_eq!(std::fs::read(&file).expect("raw read"), text.as_bytes());
        assert!(
            locals[2].is_some() && locals[3].is_some(),
            "read operands stay live"
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // Read returns the exact text, including CRLF.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::ReadText,
            vec![local(2)],
        )
        .expect("read succeeds");
        let (variant, fields) = heap_enum(&runner, locals[1].as_ref().expect("read result"));
        assert_eq!(variant, 0, "Ok");
        let Some(Value::String(string_id)) = fields.first() else {
            panic!("Ok payload must be a string");
        };
        assert_eq!(runner.text_of(*string_id).unwrap(), text);
        runner.drop_value(take_local(&mut locals, 1)).unwrap();

        // A missing parent is `NotFound` and creates nothing.
        let orphan = dir.join("no-such-dir").join("file.txt");
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        set_string_local(&mut runner, &mut locals, 2, &path_text(&orphan));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::WriteText,
            vec![local(2), local(3)],
        )
        .expect("missing parent is a typed error, not a trap");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("write result"));
        assert_eq!(
            (variant, heap_enum(&runner, &fields[0]).0),
            (1, 1),
            "Err(NotFound)"
        );
        assert!(!orphan.exists());
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // A missing file is `NotFound` on read too.
        let missing = dir.join("nope.txt");
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        set_string_local(&mut runner, &mut locals, 2, &path_text(&missing));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::ReadText,
            vec![local(2)],
        )
        .expect("missing file is a typed error, not a trap");
        let (variant, fields) = heap_enum(&runner, locals[1].as_ref().expect("read result"));
        assert_eq!(
            (variant, heap_enum(&runner, &fields[0]).0),
            (1, 1),
            "Err(NotFound)"
        );
        runner.drop_value(take_local(&mut locals, 1)).unwrap();

        // A directory and an empty path are `InvalidPath`, never a trap.
        for path in [path_text(&dir), String::new()] {
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            set_string_local(&mut runner, &mut locals, 2, &path);
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ReadText,
                vec![local(2)],
            )
            .expect("invalid path is a typed error, not a trap");
            let (variant, fields) = heap_enum(&runner, locals[1].as_ref().expect("read result"));
            assert_eq!(
                (variant, heap_enum(&runner, &fields[0]).0),
                (1, 0),
                "Err(InvalidPath) for {path:?}"
            );
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
        }

        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lookup_and_fs_ops_reject_forged_calls_without_allocations_or_effects() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "yom-interpret-fs-forge-{}-{counter}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let target = dir.join("must-not-exist.txt");
        let target_text = target.to_str().expect("temp path is text").to_owned();

        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let get_result_ty = Type::Enum(SymbolId::from_index(GET_RESULT_SYMBOL));
        let read_result_ty = Type::Enum(SymbolId::from_index(READ_RESULT_SYMBOL));
        let write_result_ty = Type::Enum(SymbolId::from_index(WRITE_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(get_result_ty),
            env_local(read_result_ty),
            env_local(write_result_ty),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::int()),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None, None, Some(Value::Int(3))];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        set_string_local(&mut runner, &mut locals, 3, &target_text);
        let baseline = runner.allocations;

        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                None,
                EnvOp::Get,
                vec![local(3)],
            ),
            "no destination",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(4),
                EnvOp::Get,
                vec![local(3)],
            ),
            "is not a Result",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ReadText,
                vec![],
            ),
            "expects 1 argument",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ReadText,
                vec![local(4)],
            ),
            "needs a string path",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::WriteText,
                vec![local(3), local(4)],
            ),
            "needs a string text",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::Get,
                vec![local(4)],
            ),
            "needs a string name",
        );
        // A forged write destination is rejected before the file
        // is created or truncated.
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(4),
                EnvOp::WriteText,
                vec![local(3), local(3)],
            ),
            "is not a Result",
        );
        assert!(!target.exists(), "forged write must have no host effect");
        assert_eq!(runner.allocations, baseline);
        assert_eq!(runner.deallocations, 0);
        assert!(locals[3].is_some(), "read operands stay live");

        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_run_dispatch_captures_streams_status_and_typed_errors() {
        use super::process::CHILD_STDERR;

        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::Enum(SymbolId::from_index(PROCESS_RUN_RESULT_SYMBOL))),
            env_local(Type::primitive(Primitive::Buffer)),
            env_local(Type::Enum(SymbolId::from_index(TERMINATION_SYMBOL))),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::Arguments),
            env_local(Type::ProcessOutput),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 6];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        set_string_local(&mut runner, &mut locals, 3, &exe_text);
        let child_args = super::process::child_args("echo-argv", &["a b", "雪"]);
        locals[4] = Some(runner.allocate_arguments(child_args));

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::ProcessRun,
            vec![local(3), local(4)],
        )
        .expect("process run succeeds (exit 7 is success)");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("run result"));
        assert_eq!(variant, 0, "Ok");
        let output_value = fields[0].clone();
        let Value::ProcessOutput(output_id) = output_value else {
            panic!("Ok payload must be a process output");
        };
        match runner.heap.get(&output_id) {
            Some(HeapObject::ProcessOutput { signaled, code, .. }) => {
                assert!(!signaled);
                assert_eq!(*code, 7);
            }
            _ => panic!("process output handle {output_id} is missing"),
        }
        assert!(
            locals[3].is_some() && locals[4].is_some(),
            "read operands stay live"
        );
        locals[5] = Some(output_value.clone());

        // `process.stdout` returns an independent copy: mutating
        // it leaves the sealed stream untouched.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::ProcessStdout,
            vec![local(5)],
        )
        .expect("stdout copy");
        let stdout_bytes = buffer_bytes(&runner, locals[1].as_ref().expect("buffer"));
        let expected_echo: Vec<Vec<u8>> = vec![b"a b".to_vec(), "雪".as_bytes().to_vec()];
        assert_eq!(
            decode_echo_segment(framed_segment(&stdout_bytes)),
            expected_echo
        );
        let Value::Buffer(buffer_id) = locals[1].as_ref().expect("buffer") else {
            panic!("stdout copy must be a buffer");
        };
        let buffer_id = *buffer_id;
        match runner.heap.get_mut(&buffer_id) {
            Some(HeapObject::Buffer { bytes, .. }) => bytes.push(99),
            _ => panic!("buffer handle {buffer_id} is missing"),
        }
        match runner.heap.get(&output_id) {
            Some(HeapObject::ProcessOutput { stdout, .. }) => {
                assert_eq!(
                    decode_echo_segment(framed_segment(stdout)),
                    expected_echo,
                    "the sealed stream is unchanged by copy mutation"
                );
            }
            _ => panic!("process output handle {output_id} is missing"),
        }
        runner.drop_value(take_local(&mut locals, 1)).unwrap();

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(1),
            EnvOp::ProcessStderr,
            vec![local(5)],
        )
        .expect("stderr copy");
        let stderr_bytes = buffer_bytes(&runner, locals[1].as_ref().expect("buffer"));
        assert_eq!(framed_segment(&stderr_bytes), CHILD_STDERR);
        runner.drop_value(take_local(&mut locals, 1)).unwrap();

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessStatus,
            vec![local(5)],
        )
        .expect("status copy");
        let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("termination"));
        assert_eq!(variant, 0, "Exited");
        assert!(matches!(fields.as_slice(), [Value::Int(7)]));
        runner.drop_value(take_local(&mut locals, 2)).unwrap();

        // The borrowed output alias in local 5 must not be dropped
        // separately: the result in local 0 owns that allocation.
        let _alias = locals[5].take();
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // Typed failures allocate only the two shells: relative
        // executable, NUL argument, then missing absolute path.
        fn check_typed_error(
            runner: &mut Runner<'_, '_>,
            function: &MirFunction,
            locals: &mut [Option<Value>],
            expected_tag: usize,
        ) {
            let local = |index: usize| Operand::Local(LocalId::from_index(index));
            env_call(
                runner,
                function,
                locals,
                Some(0),
                EnvOp::ProcessRun,
                vec![local(3), local(4)],
            )
            .expect("typed process failure is not a trap");
            let (variant, fields) = heap_enum(runner, locals[0].as_ref().expect("run result"));
            assert_eq!(variant, 1, "Err");
            assert_eq!(heap_enum(runner, &fields[0]).0, expected_tag);
            runner.drop_value(take_local(locals, 0)).unwrap();
        }

        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        set_string_local(&mut runner, &mut locals, 3, "relative/tool");
        check_typed_error(&mut runner, &function, &mut locals, 0);

        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        set_string_local(&mut runner, &mut locals, 3, &exe_text);
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        locals[4] = Some(runner.allocate_arguments(vec!["a\0b".to_owned()]));
        check_typed_error(&mut runner, &function, &mut locals, 1);

        let mut missing = std::env::current_exe().expect("current exe");
        missing.pop();
        missing.push("yom-mir-no-such-executable");
        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        set_string_local(
            &mut runner,
            &mut locals,
            3,
            missing.to_str().expect("missing path is text"),
        );
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        locals[4] = Some(runner.allocate_arguments(Vec::new()));
        check_typed_error(&mut runner, &function, &mut locals, 2);

        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn process_ops_reject_forged_calls_without_allocations_or_spawns() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::Enum(SymbolId::from_index(PROCESS_RUN_RESULT_SYMBOL))),
            env_local(Type::primitive(Primitive::Buffer)),
            env_local(Type::Enum(SymbolId::from_index(TERMINATION_SYMBOL))),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::Arguments),
            env_local(Type::ProcessOutput),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 6];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        set_string_local(&mut runner, &mut locals, 3, &exe_text);
        locals[4] = Some(runner.allocate_arguments(Vec::new()));
        locals[5] = Some(runner.allocate_process_output(vec![1], vec![2], true, 9));
        let baseline = runner.allocations;

        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessRun,
                vec![local(3), local(4)],
            ),
            "is not a Result",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::ProcessStdout,
                vec![local(5)],
            ),
            "is not buffer",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessStdout,
                vec![local(4)],
            ),
            "needs a process output",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessStatus,
                vec![local(5)],
            ),
            "is not a Termination",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::ProcessRun,
                vec![local(5), local(4)],
            ),
            "needs a string executable",
        );
        assert_eq!(
            runner.allocations, baseline,
            "forged calls allocate nothing"
        );
        assert_eq!(runner.deallocations, 0);

        // A well-formed status call over the same record reports
        // the stored signaled termination.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessStatus,
            vec![local(5)],
        )
        .expect("status of a stored record");
        let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("termination"));
        assert_eq!(variant, 1, "Signaled");
        assert!(matches!(fields.as_slice(), [Value::Int(9)]));
        runner.drop_value(take_local(&mut locals, 2)).unwrap();

        for index in [3usize, 4, 5] {
            runner.drop_value(take_local(&mut locals, index)).unwrap();
        }
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn process_run_with_limit_and_streamed_dispatch() {
        fn check_error(
            runner: &mut Runner<'_, '_>,
            function: &MirFunction,
            locals: &mut [Option<Value>],
            op: EnvOp,
            with_limit: bool,
            expected_tag: usize,
        ) {
            let local = |index: usize| Operand::Local(LocalId::from_index(index));
            let mut operands = vec![local(1), local(2)];
            if with_limit {
                operands.push(local(3));
            }
            env_call(runner, function, locals, Some(0), op, operands)
                .expect("typed process failure is not a trap");
            let (variant, fields) = heap_enum(runner, locals[0].as_ref().expect("run result"));
            assert_eq!(variant, 1, "Err");
            assert_eq!(heap_enum(runner, &fields[0]).0, expected_tag);
            runner.drop_value(take_local(locals, 0)).unwrap();
        }

        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::Enum(SymbolId::from_index(PROCESS_RUN_RESULT_SYMBOL))),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::Arguments),
            env_local(Type::int()),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 4];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        locals[2] = Some(runner.allocate_arguments(Vec::new()));

        // Negative budget after a relative executable stays
        // InvalidPath; with a valid executable it is
        // InvalidArgument. Zero is a budget: the echo child's
        // output exceeds it and the outcome is Capture.
        set_string_local(&mut runner, &mut locals, 1, "relative/tool");
        locals[3] = Some(Value::Int(-1));
        check_error(
            &mut runner,
            &function,
            &mut locals,
            EnvOp::ProcessRunWithLimit,
            true,
            0,
        );
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        set_string_local(&mut runner, &mut locals, 1, &exe_text);
        check_error(
            &mut runner,
            &function,
            &mut locals,
            EnvOp::ProcessRunWithLimit,
            true,
            1,
        );

        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        let child_args = super::process::child_args("echo-argv", &["budgeted"]);
        locals[2] = Some(runner.allocate_arguments(child_args));
        locals[3] = Some(Value::Int(0));
        check_error(
            &mut runner,
            &function,
            &mut locals,
            EnvOp::ProcessRunWithLimit,
            true,
            3,
        );

        // A sufficient caller budget captures success, and a
        // streamed run over the same operands retains nothing.
        locals[3] = Some(Value::Int(1_048_576));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::ProcessRunWithLimit,
            vec![local(1), local(2), local(3)],
        )
        .expect("budgeted run succeeds");
        let (variant, _) = heap_enum(&runner, locals[0].as_ref().expect("run result"));
        assert_eq!(variant, 0, "Ok");
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::ProcessRunStreamed,
            vec![local(1), local(2)],
        )
        .expect("streamed run succeeds");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("run result"));
        assert_eq!(variant, 0, "Ok");
        let Value::ProcessOutput(output_id) = fields[0] else {
            panic!("Ok payload must be a process output");
        };
        match runner.heap.get(&output_id) {
            Some(HeapObject::ProcessOutput {
                stdout,
                stderr,
                signaled,
                code,
            }) => {
                assert!(stdout.is_empty() && stderr.is_empty());
                assert!(!signaled);
                assert_eq!(*code, 7);
            }
            _ => panic!("process output handle {output_id} is missing"),
        }
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn process_child_op_descriptors_are_canonical() {
        use yom_types::{CanonicalType, OsEnum};

        // ADR-031 descriptor order, private names, modes and
        // canonical signatures for the ten interactive additions.
        let ops = [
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
        let names: Vec<&str> = ops.iter().map(|op| op.trusted().name()).collect();
        assert_eq!(
            names,
            [
                "__process_spawn",
                "__process_pump",
                "__process_stdout_chunk",
                "__process_stderr_chunk",
                "__process_close_stdin",
                "__process_exited",
                "__process_done",
                "__process_finish",
                "__process_cancel",
                "__process_stdin_closed",
            ]
        );
        let span = env_span();
        let process_result = |ok: CanonicalType| {
            CanonicalType::Result(
                Box::new(ok),
                Box::new(CanonicalType::Os(OsEnum::ProcessError)),
            )
        };
        let spawn = EnvOp::ProcessSpawn.signature(span);
        assert_eq!(
            spawn.params,
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Arguments,
            ]
        );
        assert_eq!(spawn.return_type, process_result(CanonicalType::Child));
        assert_eq!(spawn.param_modes, [ParamMode::Read, ParamMode::Read]);

        let pump = EnvOp::ProcessPump.signature(span);
        assert_eq!(
            pump.params,
            vec![
                CanonicalType::Child,
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::Int),
            ]
        );
        assert_eq!(
            pump.return_type,
            process_result(CanonicalType::Primitive(Primitive::Int))
        );
        assert_eq!(
            pump.param_modes,
            [
                ParamMode::Mut,
                ParamMode::Read,
                ParamMode::Read,
                ParamMode::Read
            ]
        );

        for op in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk] {
            let sig = op.signature(span);
            assert_eq!(sig.params, [CanonicalType::Child]);
            assert_eq!(sig.return_type, CanonicalType::Primitive(Primitive::Buffer));
            assert_eq!(sig.param_modes, [ParamMode::Read]);
        }
        let close = EnvOp::ProcessCloseStdin.signature(span);
        assert_eq!(close.params, [CanonicalType::Child]);
        assert_eq!(
            close.return_type,
            process_result(CanonicalType::Primitive(Primitive::Void))
        );
        assert_eq!(close.param_modes, [ParamMode::Mut]);

        for op in [
            EnvOp::ProcessExited,
            EnvOp::ProcessDone,
            EnvOp::ProcessStdinClosed,
        ] {
            let sig = op.signature(span);
            assert_eq!(sig.params, [CanonicalType::Child]);
            assert_eq!(sig.return_type, CanonicalType::Primitive(Primitive::Bool));
            assert_eq!(sig.param_modes, [ParamMode::Read]);
        }
        for op in [EnvOp::ProcessFinish, EnvOp::ProcessCancel] {
            let sig = op.signature(span);
            assert_eq!(sig.params, [CanonicalType::Child]);
            assert_eq!(
                sig.return_type,
                process_result(CanonicalType::Os(OsEnum::Termination))
            );
            assert_eq!(sig.param_modes, [ParamMode::Mut]);
        }
        // The sealed owner type itself round-trips by identity.
        assert_eq!(Type::Child.name(), "Child");
    }

    #[test]
    fn child_is_never_cloneable_and_drop_cleans_up() {
        let module = empty_module();
        let mut runner = make_runner(&module, &[]);
        let exe = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        let args = super::process::child_args("sleep", &[]);
        let child = super::process::spawn(&exe, &args).expect("sleeping child spawns");
        let value = runner.allocate_child(child);
        assert_eq!(
            runner.allocations, 3,
            "child container + two empty chunk headers, mirroring native storage"
        );

        match runner.clone_value(&value) {
            Err(RunError::Internal(message)) => {
                assert!(message.contains("never cloneable"), "{message}");
            }
            other => panic!("child clone must be an internal error, got {other:?}"),
        }

        runner.drop_value(value.clone()).expect("drop cleans up");
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty() && runner.children.is_empty());
        // A second drop retires nothing and is an internal error.
        assert!(matches!(
            runner.drop_value(value),
            Err(RunError::Internal(_))
        ));
    }

    #[test]
    fn process_child_storage_accounting_mirrors_native() {
        // Native sealed storage (runtime.c): the child container
        // plus two chunk buffer headers, plus one capacity
        // allocation per nonempty latest chunk. Spawn counts
        // 3 + result shell; a validation-passing pump allocates
        // two fresh headers (+ capacities for nonempty new
        // chunks) and frees the old chunk storage; an invalid or
        // finalized pump replaces nothing; cancel replaces
        // nothing; drop frees shell + container + chunk storage.
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let spawn_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_SPAWN_RESULT_SYMBOL));
        let pump_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_PUMP_RESULT_SYMBOL));
        let finish_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_FINISH_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(spawn_result_ty),                    // 0 spawn result
            env_local(Type::Child),                        // 1 child alias
            env_local(pump_result_ty),                     // 2 pump result
            env_local(Type::primitive(Primitive::Buffer)), // 3 chunk buffer
            env_local(finish_result_ty),                   // 4 cancel result
            env_local(Type::primitive(Primitive::String)), // 5 executable
            env_local(Type::Arguments),                    // 6 args
            env_local(Type::primitive(Primitive::Buffer)), // 7 input
            env_local(Type::int()),                        // 8 offset
            env_local(Type::int()),                        // 9 timeout
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 10];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        set_string_local(&mut runner, &mut locals, 5, &exe_text);
        let sleep_args = super::process::child_args("sleep", &[]);
        locals[6] = Some(runner.allocate_arguments(sleep_args));
        let input: &[u8] = b"abc";
        let capacity = Runner::buffer_clone_capacity(input.len()).expect("capacity");
        runner.allocations += u64::from(capacity > 0);
        let input_id = runner.allocate(HeapObject::Buffer {
            bytes: input.to_vec(),
            capacity,
        });
        locals[7] = Some(Value::Buffer(input_id));
        locals[8] = Some(Value::Int(0));
        locals[9] = Some(Value::Int(0));

        let (a0, d0) = (runner.allocations, runner.deallocations);
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::ProcessSpawn,
            vec![local(5), local(6)],
        )
        .expect("spawn sleeping child");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("spawn result"));
        assert_eq!(variant, 0, "Ok");
        assert!(matches!(fields.as_slice(), [Value::Child(_)]));
        locals[1] = fields.first().cloned();
        assert_eq!(runner.allocations, a0 + 4, "child storage 3 + result shell");
        assert_eq!(runner.deallocations, d0);

        // Both latest chunks start empty.
        for op in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                op,
                vec![local(1)],
            )
            .expect("initial chunk copy");
            assert!(buffer_bytes(&runner, locals[3].as_ref().expect("chunk")).is_empty());
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }

        // Invalid pump (offset past the end): only the error and
        // result shells move the counters, no chunk replacement.
        let (a0, d0) = (runner.allocations, runner.deallocations);
        locals[8] = Some(Value::Int(input.len() as i64 + 1));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessPump,
            vec![local(1), local(7), local(8), local(9)],
        )
        .expect("typed invalid pump");
        let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("pump result"));
        assert_eq!(variant, 1, "Err");
        assert_eq!(heap_enum(&runner, &fields[0]).0, 1, "InvalidArgument tag");
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        assert_eq!(runner.allocations, a0 + 2, "error + result shells only");
        assert_eq!(
            runner.deallocations,
            d0 + 2,
            "shells freed, chunks untouched"
        );

        // Valid pump: fresh headers (+ a capacity per nonempty
        // new chunk) allocated, old empty storage (2) freed.
        let (a0, d0) = (runner.allocations, runner.deallocations);
        locals[8] = Some(Value::Int(0));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessPump,
            vec![local(1), local(7), local(8), local(9)],
        )
        .expect("valid pump");
        let (variant, _) = heap_enum(&runner, locals[2].as_ref().expect("pump result"));
        assert_eq!(variant, 0, "Ok pump");
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        let mut new_lens = [0usize; 2];
        for (slot, op) in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk]
            .into_iter()
            .enumerate()
        {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                op,
                vec![local(1)],
            )
            .expect("chunk copy after pump");
            new_lens[slot] = buffer_bytes(&runner, locals[3].as_ref().expect("chunk")).len();
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }
        let new_nonempty = new_lens.iter().filter(|len| **len > 0).count() as u64;
        let copy_allocations: u64 = new_lens
            .iter()
            .map(|len| if *len > 0 { 2 } else { 1 })
            .sum();
        assert_eq!(
            runner.allocations,
            a0 + 1 + 2 + new_nonempty + copy_allocations,
            "result shell + fresh headers + new capacities + copies"
        );
        assert_eq!(
            runner.deallocations,
            d0 + 1 + 2 + copy_allocations,
            "result shell + old empty chunk storage + copies"
        );

        // Cancel replaces no chunks: only termination + result
        // shells move, and the latest chunk lengths survive.
        let (a0, d0) = (runner.allocations, runner.deallocations);
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(4),
            EnvOp::ProcessCancel,
            vec![local(1)],
        )
        .expect("cancel sleeping child");
        let (variant, _) = heap_enum(&runner, locals[4].as_ref().expect("cancel result"));
        assert_eq!(variant, 0, "Ok cancel");
        assert_eq!(runner.allocations, a0 + 2, "termination + result shells");
        assert_eq!(runner.deallocations, d0, "nothing freed by cancel itself");
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        assert_eq!(runner.deallocations, d0 + 2);
        for (slot, op) in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk]
            .into_iter()
            .enumerate()
        {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                op,
                vec![local(1)],
            )
            .expect("chunk copy after cancel");
            assert_eq!(
                buffer_bytes(&runner, locals[3].as_ref().expect("chunk")).len(),
                new_lens[slot],
                "cancel does not replace chunks"
            );
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }

        // A pump after finalization is InvalidArgument and, again,
        // replaces nothing.
        let (a0, d0) = (runner.allocations, runner.deallocations);
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessPump,
            vec![local(1), local(7), local(8), local(9)],
        )
        .expect("typed finalized pump");
        let (variant, _) = heap_enum(&runner, locals[2].as_ref().expect("pump result"));
        assert_eq!(variant, 1, "Err");
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        assert_eq!(runner.allocations, a0 + 2, "error + result shells only");
        assert_eq!(runner.deallocations, d0 + 2);

        // Drop frees the result shell, the container, and the
        // chunk storage (2 headers + new capacities) exactly.
        let (a0, d0) = (runner.allocations, runner.deallocations);
        let _alias = locals[1].take();
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        assert_eq!(runner.allocations, a0, "drop allocates nothing");
        assert_eq!(
            runner.deallocations,
            d0 + 4 + new_nonempty,
            "result shell + container + 2 headers + capacities"
        );
        for index in [5usize, 6, 7] {
            runner.drop_value(take_local(&mut locals, index)).unwrap();
        }
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty() && runner.children.is_empty());
    }

    #[test]
    fn process_child_dispatch_duplex_close_finish_and_invalid_mutations() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let spawn_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_SPAWN_RESULT_SYMBOL));
        let pump_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_PUMP_RESULT_SYMBOL));
        let close_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_CLOSE_RESULT_SYMBOL));
        let finish_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_FINISH_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(spawn_result_ty),                    // 0 spawn result
            env_local(Type::Child),                        // 1 child alias
            env_local(pump_result_ty),                     // 2 pump result
            env_local(Type::primitive(Primitive::Buffer)), // 3 chunk buffer
            env_local(Type::bool()),                       // 4 exited
            env_local(Type::bool()),                       // 5 done
            env_local(Type::bool()),                       // 6 stdin_closed
            env_local(close_result_ty),                    // 7 close result
            env_local(finish_result_ty),                   // 8 finish result
            env_local(Type::primitive(Primitive::String)), // 9 executable
            env_local(Type::Arguments),                    // 10 args
            env_local(Type::primitive(Primitive::Buffer)), // 11 input
            env_local(Type::int()),                        // 12 offset
            env_local(Type::int()),                        // 13 timeout
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 14];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        set_string_local(&mut runner, &mut locals, 9, &exe_text);
        let child_args = super::process::child_args("duplex-echo", &[]);
        locals[10] = Some(runner.allocate_arguments(child_args));

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::ProcessSpawn,
            vec![local(9), local(10)],
        )
        .expect("spawn duplex child");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("spawn result"));
        assert_eq!(variant, 0, "Ok");
        assert!(matches!(fields.as_slice(), [Value::Child(_)]));
        locals[1] = fields.first().cloned();

        let input: &[u8] = b"ping\x00live";
        let capacity = Runner::buffer_clone_capacity(input.len()).expect("capacity");
        runner.allocations += u64::from(capacity > 0); // backing storage
        let input_id = runner.allocate(HeapObject::Buffer {
            bytes: input.to_vec(),
            capacity,
        });
        locals[11] = Some(Value::Buffer(input_id));
        locals[13] = Some(Value::Int(1_000));
        let mut offset: i64 = 0;
        let mut stdout_total: Vec<u8> = Vec::new();

        // Deliver the input, copying the replaced stdout chunk
        // after every pump (the echo may lag the writes).
        while offset < input.len() as i64 {
            locals[12] = Some(Value::Int(offset));
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::ProcessPump,
                vec![local(1), local(11), local(12), local(13)],
            )
            .expect("pump delivers input");
            let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("pump result"));
            assert_eq!(variant, 0, "Ok pump");
            let accepted = match fields.as_slice() {
                [Value::Int(accepted)] => *accepted,
                other => panic!("pump Ok payload must be int, got {other:?}"),
            };
            assert!(accepted > 0, "delivery progresses");
            offset += accepted;
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::ProcessStdoutChunk,
                vec![local(1)],
            )
            .expect("stdout chunk copy");
            stdout_total
                .extend_from_slice(&buffer_bytes(&runner, locals[3].as_ref().expect("chunk")));
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }
        while !stdout_total
            .windows(input.len())
            .any(|window| window == input)
        {
            locals[12] = Some(Value::Int(offset));
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::ProcessPump,
                vec![local(1), local(11), local(12), local(13)],
            )
            .expect("pump collects echo");
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::ProcessStdoutChunk,
                vec![local(1)],
            )
            .expect("stdout chunk copy");
            stdout_total
                .extend_from_slice(&buffer_bytes(&runner, locals[3].as_ref().expect("chunk")));
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }

        // Queries before close: still waiting for stdin EOF.
        for (dest, op) in [
            (4usize, EnvOp::ProcessExited),
            (5, EnvOp::ProcessDone),
            (6, EnvOp::ProcessStdinClosed),
        ] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(dest),
                op,
                vec![local(1)],
            )
            .expect("query before close");
            assert_eq!(locals[dest], Some(Value::Bool(false)));
            runner.drop_value(take_local(&mut locals, dest)).unwrap();
        }

        // Close is idempotent, then drain to done.
        for _ in 0..2 {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(7),
                EnvOp::ProcessCloseStdin,
                vec![local(1)],
            )
            .expect("close stdin");
            let (variant, fields) = heap_enum(&runner, locals[7].as_ref().expect("close result"));
            assert_eq!(variant, 0, "Ok close");
            assert!(fields.is_empty(), "unit Ok");
            runner.drop_value(take_local(&mut locals, 7)).unwrap();
        }
        let mut stderr_total: Vec<u8> = Vec::new();
        let mut last_stdout_chunk: Vec<u8> = Vec::new();
        let mut last_stderr_chunk: Vec<u8> = Vec::new();
        for _ in 0..1_000 {
            locals[12] = Some(Value::Int(offset));
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::ProcessPump,
                vec![local(1), local(11), local(12), local(13)],
            )
            .expect("drain pump");
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::ProcessStdoutChunk,
                vec![local(1)],
            )
            .expect("stdout chunk");
            last_stdout_chunk = buffer_bytes(&runner, locals[3].as_ref().expect("chunk"));
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                EnvOp::ProcessStderrChunk,
                vec![local(1)],
            )
            .expect("stderr chunk");
            last_stderr_chunk = buffer_bytes(&runner, locals[3].as_ref().expect("chunk"));
            stderr_total.extend_from_slice(&last_stderr_chunk);
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(5),
                EnvOp::ProcessDone,
                vec![local(1)],
            )
            .expect("done query");
            let done = locals[5] == Some(Value::Bool(true));
            runner.drop_value(take_local(&mut locals, 5)).unwrap();
            if done {
                break;
            }
        }
        assert!(
            stdout_total
                .windows(input.len())
                .any(|window| window == input)
        );
        assert!(
            stderr_total
                .windows(b"stdin-eof".len())
                .any(|window| window == b"stdin-eof")
        );

        // A valid pump on the already-drained child still
        // replaces both chunk buffers, exactly like native
        // `yom_child_replace_chunks` before its done check: two
        // fresh headers are allocated, the previous storage
        // (headers + capacities) is freed, and the new chunks
        // are empty. The two empty chunk copies below each count
        // their one buffer allocation.
        let old_nonempty =
            u64::from(!last_stdout_chunk.is_empty()) + u64::from(!last_stderr_chunk.is_empty());
        let (a0, d0) = (runner.allocations, runner.deallocations);
        locals[12] = Some(Value::Int(offset));
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(2),
            EnvOp::ProcessPump,
            vec![local(1), local(11), local(12), local(13)],
        )
        .expect("drained pump");
        let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("pump result"));
        assert_eq!(variant, 0, "Ok drained pump");
        assert!(matches!(fields.as_slice(), [Value::Int(0)]));
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        for op in [EnvOp::ProcessStdoutChunk, EnvOp::ProcessStderrChunk] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(3),
                op,
                vec![local(1)],
            )
            .expect("chunk after drained pump");
            assert!(buffer_bytes(&runner, locals[3].as_ref().expect("chunk")).is_empty());
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
        }
        assert_eq!(
            runner.allocations,
            a0 + 1 + 2 + 2,
            "result shell + fresh headers + two empty copies"
        );
        assert_eq!(
            runner.deallocations,
            d0 + 1 + (2 + old_nonempty) + 2,
            "result shell + replaced storage + copies"
        );
        last_stdout_chunk.clear();
        last_stderr_chunk.clear();

        // Chunk copies survive finalization unchanged.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(3),
            EnvOp::ProcessStdoutChunk,
            vec![local(1)],
        )
        .expect("chunk before finish");
        let kept_chunk = buffer_bytes(&runner, locals[3].as_ref().expect("chunk"));
        assert_eq!(kept_chunk, last_stdout_chunk);
        runner.drop_value(take_local(&mut locals, 3)).unwrap();

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(8),
            EnvOp::ProcessFinish,
            vec![local(1)],
        )
        .expect("finish after done");
        let (variant, fields) = heap_enum(&runner, locals[8].as_ref().expect("finish result"));
        assert_eq!(variant, 0, "Ok finish");
        let (term_variant, term_fields) = heap_enum(&runner, &fields[0]);
        assert_eq!(term_variant, 0, "Exited");
        assert_eq!(term_fields, [Value::Int(7)]);
        runner.drop_value(take_local(&mut locals, 8)).unwrap();

        for (dest, op) in [
            (4usize, EnvOp::ProcessExited),
            (5, EnvOp::ProcessDone),
            (6, EnvOp::ProcessStdinClosed),
        ] {
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(dest),
                op,
                vec![local(1)],
            )
            .expect("flag after finish");
            assert_eq!(locals[dest], Some(Value::Bool(true)));
            runner.drop_value(take_local(&mut locals, dest)).unwrap();
        }
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(3),
            EnvOp::ProcessStdoutChunk,
            vec![local(1)],
        )
        .expect("chunk after finish");
        assert_eq!(
            buffer_bytes(&runner, locals[3].as_ref().expect("chunk")),
            kept_chunk
        );
        runner.drop_value(take_local(&mut locals, 3)).unwrap();

        // Mutations after finish are typed InvalidArgument (tag 1).
        for (dest, op, operands) in [
            (
                2usize,
                EnvOp::ProcessPump,
                vec![local(1), local(11), local(12), local(13)],
            ),
            (7, EnvOp::ProcessCloseStdin, vec![local(1)]),
            (8, EnvOp::ProcessFinish, vec![local(1)]),
            (8, EnvOp::ProcessCancel, vec![local(1)]),
        ] {
            locals[12] = Some(Value::Int(0));
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(dest),
                op,
                operands,
            )
            .expect("typed invalid mutation");
            let (variant, fields) =
                heap_enum(&runner, locals[dest].as_ref().expect("error result"));
            assert_eq!(variant, 1, "Err");
            assert_eq!(heap_enum(&runner, &fields[0]).0, 1, "InvalidArgument tag");
            runner.drop_value(take_local(&mut locals, dest)).unwrap();
        }

        // The alias in local 1 borrows the owner in local 0.
        let _alias = locals[1].take();
        for index in [0usize, 9, 10, 11] {
            runner.drop_value(take_local(&mut locals, index)).unwrap();
        }
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty() && runner.children.is_empty());
    }

    #[test]
    fn process_child_ops_reject_forged_calls_without_allocations_or_spawns() {
        let module = env_module();
        let mut runner = make_runner(&module, &[]);
        let spawn_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_SPAWN_RESULT_SYMBOL));
        let pump_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_PUMP_RESULT_SYMBOL));
        let close_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_CLOSE_RESULT_SYMBOL));
        let finish_result_ty = Type::Enum(SymbolId::from_index(PROCESS_CHILD_FINISH_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(spawn_result_ty),                    // 0
            env_local(pump_result_ty),                     // 1
            env_local(Type::primitive(Primitive::Buffer)), // 2
            env_local(Type::bool()),                       // 3 (unused dest)
            env_local(close_result_ty),                    // 4
            env_local(finish_result_ty),                   // 5
            env_local(Type::primitive(Primitive::String)), // 6 executable
            env_local(Type::Arguments),                    // 7 args
            env_local(Type::Child),                        // 8 child
            env_local(Type::int()),                        // 9 offset
            env_local(Type::int()),                        // 10 timeout
        ]);
        let mut locals: Vec<Option<Value>> = vec![None; 11];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));
        let exe_text = std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned();
        set_string_local(&mut runner, &mut locals, 6, &exe_text);
        locals[7] = Some(runner.allocate_arguments(Vec::new()));
        let sleep_args = super::process::child_args("sleep", &[]);
        let real_child = runner.allocate_child(
            super::process::spawn(&exe_text, &sleep_args).expect("sleeping child spawns"),
        );
        locals[8] = Some(real_child.clone());
        let input_id = runner.allocate(HeapObject::Buffer {
            bytes: Vec::new(),
            capacity: 0,
        });
        locals[2] = Some(Value::Buffer(input_id));
        locals[9] = Some(Value::Int(0));
        locals[10] = Some(Value::Int(0));
        let baseline = runner.allocations;

        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessSpawn,
                vec![local(6), local(7)],
            ),
            "is not Child",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::ProcessPump,
                vec![local(8), local(2), local(9), local(10)],
            ),
            "is not int",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessPump,
                vec![local(7), local(2), local(9), local(10)],
            ),
            "needs a child",
        );
        locals[8] = Some(Value::Child(999_999));
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::ProcessPump,
                vec![local(8), local(2), local(9), local(10)],
            ),
            "invalid child handle",
        );
        locals[8] = Some(real_child.clone());
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::ProcessStdoutChunk,
                vec![local(8)],
            ),
            "is not buffer",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::ProcessExited,
                vec![local(8)],
            ),
            "is not bool",
        );
        assert_internal(
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::ProcessStderrChunk,
                vec![local(7)],
            ),
            "needs a child",
        );
        assert_eq!(
            runner.allocations, baseline,
            "forged calls allocate nothing"
        );
        assert_eq!(runner.deallocations, 0);

        // The real child is untouched and cancellable, which also
        // proves no forged call above spawned or mutated it.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(5),
            EnvOp::ProcessCancel,
            vec![local(8)],
        )
        .expect("cancel real child");
        let (variant, _) = heap_enum(&runner, locals[5].as_ref().expect("cancel result"));
        assert_eq!(variant, 0, "Ok cancel");
        runner.drop_value(take_local(&mut locals, 5)).unwrap();
        for index in [2usize, 6, 7, 8] {
            runner.drop_value(take_local(&mut locals, index)).unwrap();
        }
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty() && runner.children.is_empty());
    }

    const JSON_ERROR_SYMBOL: usize = 100;
    const JSON_PARSE_RESULT_SYMBOL: usize = 101;
    const JSON_OPTION_SYMBOL: usize = 102;
    const JSON_EXTRACT_RESULT_SYMBOL: usize = 103;
    const JSON_STRING_RESULT_SYMBOL: usize = 104;
    const JSON_INT_RESULT_SYMBOL: usize = 105;
    const JSON_BOOL_RESULT_SYMBOL: usize = 106;

    /// The canonical `JsonError` metadata (ADR-030): tags 0..=5
    /// carry one `int` payload, tags 6..=8 are unit, layout 16/8.
    fn json_error_enum() -> MirEnum {
        MirEnum {
            symbol: SymbolId::from_index(JSON_ERROR_SYMBOL),
            name: "JsonError".to_owned(),
            variants: vec![
                env_variant("InvalidSyntax", 0, &[Type::int()]),
                env_variant("TrailingData", 1, &[Type::int()]),
                env_variant("DuplicateKey", 2, &[Type::int()]),
                env_variant("InvalidUnicode", 3, &[Type::int()]),
                env_variant("LimitExceeded", 4, &[Type::int()]),
                env_variant("InvalidText", 5, &[Type::int()]),
                env_variant("WrongKind", 6, &[]),
                env_variant("NotInteger", 7, &[]),
                env_variant("OutOfRange", 8, &[]),
            ],
            copyable: true,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }
    }

    fn json_result_enum(symbol: usize, name: &str, ok_ty: Type, copyable: bool) -> MirEnum {
        MirEnum {
            symbol: SymbolId::from_index(symbol),
            name: name.to_owned(),
            variants: vec![
                env_variant("Ok", 0, &[ok_ty]),
                env_variant(
                    "Err",
                    1,
                    &[Type::Enum(SymbolId::from_index(JSON_ERROR_SYMBOL))],
                ),
            ],
            copyable,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }
    }

    /// Hand-built canonical JSON metadata: `JsonError`,
    /// `Result[JsonValue, JsonError]`, `Option[JsonValue]`,
    /// `Result[Option[JsonValue], JsonError]`,
    /// `Result[string, JsonError]`, `Result[int, JsonError]` and
    /// `Result[bool, JsonError]`.
    fn json_module() -> MirModule {
        MirModule {
            structs: Vec::new(),
            enums: vec![
                json_error_enum(),
                json_result_enum(
                    JSON_PARSE_RESULT_SYMBOL,
                    "Result[JsonValue, JsonError]",
                    Type::JsonValue,
                    false,
                ),
                MirEnum {
                    symbol: SymbolId::from_index(JSON_OPTION_SYMBOL),
                    name: "Option[JsonValue]".to_owned(),
                    variants: vec![
                        env_variant("None", 0, &[]),
                        env_variant("Some", 1, &[Type::JsonValue]),
                    ],
                    copyable: false,
                    payload_offset: 8,
                    layout: Layout { size: 16, align: 8 },
                },
                json_result_enum(
                    JSON_EXTRACT_RESULT_SYMBOL,
                    "Result[Option[JsonValue], JsonError]",
                    Type::Enum(SymbolId::from_index(JSON_OPTION_SYMBOL)),
                    false,
                ),
                json_result_enum(
                    JSON_STRING_RESULT_SYMBOL,
                    "Result[string, JsonError]",
                    Type::primitive(Primitive::String),
                    false,
                ),
                json_result_enum(
                    JSON_INT_RESULT_SYMBOL,
                    "Result[int, JsonError]",
                    Type::int(),
                    true,
                ),
                json_result_enum(
                    JSON_BOOL_RESULT_SYMBOL,
                    "Result[bool, JsonError]",
                    Type::bool(),
                    true,
                ),
            ],
            functions: Vec::new(),
            tests: Vec::new(),
        }
    }

    fn json_value_id_of(value: &Value) -> u64 {
        let Value::Json(id) = value else {
            panic!("expected a json value, got {value:?}");
        };
        *id
    }

    fn json_serialized(runner: &Runner<'_, '_>, value: &Value) -> String {
        let id = json_value_id_of(value);
        match runner.heap.get(&id) {
            Some(HeapObject::JsonValue { value: engine }) => super::json::serialize(engine),
            _ => panic!("json value handle {id} is missing"),
        }
    }

    fn set_json_local(
        runner: &mut Runner<'_, '_>,
        locals: &mut [Option<Value>],
        index: usize,
        text: &str,
    ) -> u64 {
        let engine = super::json::parse(text).expect("valid test JSON");
        let value = runner.allocate_json_value(engine);
        let id = json_value_id_of(&value);
        locals[index] = Some(value);
        id
    }

    fn assert_json_error(runner: &Runner<'_, '_>, result: &Value, tag: usize, payload: &[Value]) {
        let (variant, fields) = heap_enum(runner, result);
        assert_eq!(variant, 1, "Err");
        assert_eq!(fields.len(), 1, "Err payload");
        let (error_variant, error_fields) = heap_enum(runner, &fields[0]);
        assert_eq!(error_variant, tag, "JsonError tag");
        assert_eq!(error_fields.as_slice(), payload, "JsonError payload");
    }

    fn json_object_count(runner: &Runner<'_, '_>) -> usize {
        runner
            .heap
            .values()
            .filter(|object| matches!(object, HeapObject::JsonValue { .. }))
            .count()
    }

    /// The serialized payload of an `Ok(Some(JsonValue))` extract
    /// result, asserting both shells on the way.
    fn json_some_serialized(runner: &Runner<'_, '_>, result: &Value) -> String {
        let (variant, fields) = heap_enum(runner, result);
        assert_eq!(variant, 0, "Ok");
        assert_eq!(fields.len(), 1);
        let (option_variant, option_fields) = heap_enum(runner, &fields[0]);
        assert_eq!(option_variant, 1, "Some");
        assert_eq!(option_fields.len(), 1);
        json_serialized(runner, &option_fields[0])
    }

    /// Asserts an `Ok(None)` extract result: unit `None` inside `Ok`.
    fn assert_json_none_result(runner: &Runner<'_, '_>, result: &Value) {
        let (variant, fields) = heap_enum(runner, result);
        assert_eq!(variant, 0, "Ok");
        assert_eq!(fields.len(), 1);
        let (option_variant, option_fields) = heap_enum(runner, &fields[0]);
        assert_eq!(option_variant, 0, "None");
        assert!(option_fields.is_empty());
    }

    fn unpack_enum(
        runner: &mut Runner<'_, '_>,
        function: &MirFunction,
        locals: &mut [Option<Value>],
        object: usize,
        enum_symbol: usize,
        variant_index: usize,
        dest: usize,
    ) {
        let instruction = Instruction {
            kind: InstructionKind::EnumUnpack {
                object: LocalId::from_index(object),
                enum_symbol: SymbolId::from_index(enum_symbol),
                variant_index,
                dests: vec![LocalId::from_index(dest)],
            },
            span: env_span(),
        };
        runner
            .exec_instruction(function, locals, &instruction)
            .expect("enum unpack");
    }

    fn assert_json_balanced(runner: &Runner<'_, '_>) {
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }

    #[test]
    fn json_parse_success_and_error_tags_allocate_exactly() {
        let module = json_module();
        let mut runner = make_runner(&module, &[]);
        let parse_result_ty = Type::Enum(SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL));
        let function = env_function(vec![
            env_local(parse_result_ty),
            env_local(Type::primitive(Primitive::String)),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        set_string_local(&mut runner, &mut locals, 1, "{\"a\":[1,null]}");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonParse,
            vec![local(1)],
        )
        .expect("parse success");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        assert_eq!(fields.len(), 1);
        assert_eq!(json_serialized(&runner, &fields[0]), "{\"a\":[1,null]}");
        assert_eq!(
            runner.allocations - runner.deallocations,
            5,
            "input string + JsonValue owner (3) + Result shell"
        );
        assert!(locals[1].is_some(), "read operand stays live");
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_json_balanced(&runner);

        // Every parse error tag carries its engine offset; none of
        // them allocates a JsonValue owner or a string.
        let deep = format!("{}{}", "[".repeat(65), "]".repeat(65));
        let cases: Vec<(&str, usize, i64)> = vec![
            ("", 0, 0),
            ("{}x", 1, 2),
            ("{\"a\":1,\"a\":2}", 2, 7),
            ("\"\\uD800\"", 3, 1),
            (deep.as_str(), 4, 64),
        ];
        for (text, tag, offset) in cases {
            set_string_local(&mut runner, &mut locals, 1, text);
            assert_eq!(runner.allocations - runner.deallocations, 1);
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::JsonParse,
                vec![local(1)],
            )
            .expect("parse failure is a typed Err");
            assert_json_error(
                &runner,
                locals[0].as_ref().expect("result"),
                tag,
                &[Value::Int(offset)],
            );
            assert_eq!(
                runner.allocations - runner.deallocations,
                3,
                "input string + JsonError/Result shells for {text:?}"
            );
            assert_eq!(json_object_count(&runner), 0, "no owner for {text:?}");
            runner.drop_value(take_local(&mut locals, 0)).unwrap();
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            assert_json_balanced(&runner);
        }
    }

    #[test]
    fn json_field_at_present_absent_wrong_kind_and_parent_independence() {
        let module = json_module();
        let mut runner = make_runner(&module, &[]);
        let extract_result_ty = Type::Enum(SymbolId::from_index(JSON_EXTRACT_RESULT_SYMBOL));
        let option_ty = Type::Enum(SymbolId::from_index(JSON_OPTION_SYMBOL));
        let function = env_function(vec![
            env_local(extract_result_ty),
            env_local(Type::JsonValue),
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::JsonValue),
            env_local(Type::JsonValue),
            env_local(option_ty),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None, None, None, None];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        set_json_local(
            &mut runner,
            &mut locals,
            1,
            "{\"name\":\"雪\",\"items\":[null,true,{\"n\":1.20e+3}],\"nothing\":null}",
        );

        // Present member: fresh subtree owner (3) + Some + Result.
        set_string_local(&mut runner, &mut locals, 2, "name");
        let live = runner.allocations - runner.deallocations;
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(1), local(2)],
        )
        .expect("field present");
        assert_eq!(runner.allocations - runner.deallocations, live + 5);
        assert_eq!(
            json_some_serialized(&runner, locals[0].as_ref().expect("result")),
            "\"雪\""
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // A present JSON null is a value, distinct from absence.
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        set_string_local(&mut runner, &mut locals, 2, "nothing");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(1), local(2)],
        )
        .expect("field present null");
        assert_eq!(
            json_some_serialized(&runner, locals[0].as_ref().expect("result")),
            "null"
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // Chain: field "items" unpacked through both shells into a
        // standalone owner, freeing only the two shells.
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        set_string_local(&mut runner, &mut locals, 2, "items");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(1), local(2)],
        )
        .expect("field items");
        unpack_enum(
            &mut runner,
            &function,
            &mut locals,
            0,
            JSON_EXTRACT_RESULT_SYMBOL,
            0,
            5,
        );
        unpack_enum(
            &mut runner,
            &function,
            &mut locals,
            5,
            JSON_OPTION_SYMBOL,
            1,
            3,
        );
        assert!(locals[0].is_none() && locals[5].is_none());
        assert_eq!(
            json_serialized(&runner, locals[3].as_ref().expect("items")),
            "[null,true,{\"n\":1.20e+3}]"
        );
        runner.drop_value(take_local(&mut locals, 2)).unwrap();

        // at 0 is present null; at 2 is the nested object.
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonAt,
            vec![local(3), Operand::Const(ConstValue::Int(0))],
        )
        .expect("at present null");
        assert_eq!(
            json_some_serialized(&runner, locals[0].as_ref().expect("result")),
            "null"
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonAt,
            vec![local(3), Operand::Const(ConstValue::Int(2))],
        )
        .expect("at present object");
        unpack_enum(
            &mut runner,
            &function,
            &mut locals,
            0,
            JSON_EXTRACT_RESULT_SYMBOL,
            0,
            5,
        );
        unpack_enum(
            &mut runner,
            &function,
            &mut locals,
            5,
            JSON_OPTION_SYMBOL,
            1,
            4,
        );
        assert_eq!(
            json_serialized(&runner, locals[4].as_ref().expect("nested")),
            "{\"n\":1.20e+3}"
        );

        // field on the nested object keeps its exact number token.
        set_string_local(&mut runner, &mut locals, 2, "n");
        let live = runner.allocations - runner.deallocations;
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(4), local(2)],
        )
        .expect("nested field");
        assert_eq!(runner.allocations - runner.deallocations, live + 5);
        assert_eq!(
            json_some_serialized(&runner, locals[0].as_ref().expect("result")),
            "1.20e+3"
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();

        // Absence allocates only the two shells and no new owner:
        // a missing top-level key ("n" is not a member of the root),
        // a past-end index and a negative index.
        let owners_before = json_object_count(&runner);
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(1), local(2)],
        )
        .expect("field absent is Ok(None)");
        assert_json_none_result(&runner, locals[0].as_ref().expect("result"));
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        for index in [3i64, -1] {
            let live = runner.allocations - runner.deallocations;
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(0),
                EnvOp::JsonAt,
                vec![local(3), Operand::Const(ConstValue::Int(index))],
            )
            .expect("at absent is Ok(None)");
            assert_json_none_result(&runner, locals[0].as_ref().expect("result"));
            assert_eq!(
                runner.allocations - runner.deallocations,
                live + 2,
                "absence allocates only Option/Result shells"
            );
            runner.drop_value(take_local(&mut locals, 0)).unwrap();
        }
        assert_eq!(json_object_count(&runner), owners_before);

        // Wrong kind allocates only the unit error and result shells.
        for (op, first) in [(EnvOp::JsonField, 3usize), (EnvOp::JsonAt, 1usize)] {
            let args = if op == EnvOp::JsonField {
                vec![local(first), local(2)]
            } else {
                vec![local(first), Operand::Const(ConstValue::Int(0))]
            };
            let live = runner.allocations - runner.deallocations;
            env_call(&mut runner, &function, &mut locals, Some(0), op, args)
                .expect("wrong kind is a typed Err");
            assert_json_error(&runner, locals[0].as_ref().expect("result"), 6, &[]);
            assert_eq!(runner.allocations - runner.deallocations, live + 2);
            runner.drop_value(take_local(&mut locals, 0)).unwrap();
        }
        runner.drop_value(take_local(&mut locals, 2)).unwrap();

        // The extracted nested object stays valid and usable after
        // its parent and grandparent are dropped.
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        assert_eq!(
            json_object_count(&runner),
            1,
            "only the extracted owner remains"
        );
        assert_eq!(
            json_serialized(&runner, locals[4].as_ref().expect("nested")),
            "{\"n\":1.20e+3}"
        );
        set_string_local(&mut runner, &mut locals, 2, "n");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonField,
            vec![local(4), local(2)],
        )
        .expect("extracted subtree works after parent drop");
        assert_eq!(
            json_some_serialized(&runner, locals[0].as_ref().expect("result")),
            "1.20e+3"
        );
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        runner.drop_value(take_local(&mut locals, 4)).unwrap();
        assert_json_balanced(&runner);
    }

    #[test]
    fn json_serialize_and_is_null_allocate_exactly() {
        let module = json_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::primitive(Primitive::String)),
            env_local(Type::bool()),
            env_local(Type::JsonValue),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        set_json_local(&mut runner, &mut locals, 2, "{\"b\":[1, 2]}");
        let before = runner.allocations;
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonSerialize,
            vec![local(2)],
        )
        .expect("serialize");
        assert_eq!(runner.allocations, before + 1, "one fresh string");
        let Some(Value::String(string_id)) = locals[0].as_ref() else {
            panic!("serialize payload must be a string");
        };
        assert_eq!(runner.text_of(*string_id).unwrap(), "{\"b\":[1,2]}");
        assert!(locals[2].is_some(), "read operand stays live");
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 2)).unwrap();
        assert_json_balanced(&runner);

        for (text, expected) in [("null", true), ("0", false), ("\"x\"", false)] {
            set_json_local(&mut runner, &mut locals, 2, text);
            let before = runner.allocations;
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::JsonIsNull,
                vec![local(2)],
            )
            .expect("is_null");
            assert_eq!(runner.allocations, before, "is_null allocates nothing");
            assert_eq!(locals[1], Some(Value::Bool(expected)), "is_null({text})");
            assert!(locals[2].is_some(), "read operand stays live");
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            assert_json_balanced(&runner);
        }
    }

    #[test]
    fn json_as_string_int_bool_results_and_unit_errors() {
        let module = json_module();
        let mut runner = make_runner(&module, &[]);
        let function = env_function(vec![
            env_local(Type::Enum(SymbolId::from_index(JSON_STRING_RESULT_SYMBOL))),
            env_local(Type::Enum(SymbolId::from_index(JSON_INT_RESULT_SYMBOL))),
            env_local(Type::Enum(SymbolId::from_index(JSON_BOOL_RESULT_SYMBOL))),
            env_local(Type::JsonValue),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None, None];
        let local = |index: usize| Operand::Local(LocalId::from_index(index));

        // as_string success: decoded string (1) + Result shell (1).
        set_json_local(&mut runner, &mut locals, 3, "\"héllo \\uD83D\\uDE00\"");
        let live = runner.allocations - runner.deallocations;
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonAsString,
            vec![local(3)],
        )
        .expect("as_string success");
        let (variant, fields) = heap_enum(&runner, locals[0].as_ref().expect("result"));
        assert_eq!(variant, 0, "Ok");
        assert_eq!(fields.len(), 1);
        let Some(Value::String(string_id)) = fields.first() else {
            panic!("Ok payload must be a string");
        };
        assert_eq!(runner.text_of(*string_id).unwrap(), "héllo 😀");
        assert_eq!(runner.allocations - runner.deallocations, live + 2);
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        assert_json_balanced(&runner);

        // as_string wrong kind: only the unit error and result shells.
        set_json_local(&mut runner, &mut locals, 3, "1");
        env_call(
            &mut runner,
            &function,
            &mut locals,
            Some(0),
            EnvOp::JsonAsString,
            vec![local(3)],
        )
        .expect("as_string wrong kind is a typed Err");
        assert_json_error(&runner, locals[0].as_ref().expect("result"), 6, &[]);
        runner.drop_value(take_local(&mut locals, 0)).unwrap();
        runner.drop_value(take_local(&mut locals, 3)).unwrap();
        assert_json_balanced(&runner);

        // as_int: success allocates only the shell; NotInteger,
        // OutOfRange and WrongKind are unit errors.
        let int_cases: [(&str, Result<i64, usize>); 6] = [
            ("42", Ok(42)),
            ("-0", Ok(0)),
            ("1.0", Err(7)),
            ("1e0", Err(7)),
            ("9223372036854775808", Err(8)),
            ("\"1\"", Err(6)),
        ];
        for (text, expected) in int_cases {
            set_json_local(&mut runner, &mut locals, 3, text);
            let live = runner.allocations - runner.deallocations;
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(1),
                EnvOp::JsonAsInt,
                vec![local(3)],
            )
            .unwrap_or_else(|error| panic!("as_int on {text} failed: {error:?}"));
            match expected {
                Ok(number) => {
                    let (variant, fields) = heap_enum(&runner, locals[1].as_ref().expect("result"));
                    assert_eq!(variant, 0, "Ok for {text}");
                    assert_eq!(fields, vec![Value::Int(number)], "payload for {text}");
                    assert_eq!(runner.allocations - runner.deallocations, live + 1);
                }
                Err(tag) => {
                    assert_json_error(&runner, locals[1].as_ref().expect("result"), tag, &[]);
                    assert_eq!(runner.allocations - runner.deallocations, live + 2);
                }
            }
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
            assert_json_balanced(&runner);
        }

        // as_bool: success allocates only the shell.
        let bool_cases: [(&str, Result<bool, usize>); 3] =
            [("true", Ok(true)), ("false", Ok(false)), ("0", Err(6))];
        for (text, expected) in bool_cases {
            set_json_local(&mut runner, &mut locals, 3, text);
            let live = runner.allocations - runner.deallocations;
            env_call(
                &mut runner,
                &function,
                &mut locals,
                Some(2),
                EnvOp::JsonAsBool,
                vec![local(3)],
            )
            .unwrap_or_else(|error| panic!("as_bool on {text} failed: {error:?}"));
            match expected {
                Ok(flag) => {
                    let (variant, fields) = heap_enum(&runner, locals[2].as_ref().expect("result"));
                    assert_eq!(variant, 0, "Ok for {text}");
                    assert_eq!(fields, vec![Value::Bool(flag)], "payload for {text}");
                    assert_eq!(runner.allocations - runner.deallocations, live + 1);
                }
                Err(tag) => {
                    assert_json_error(&runner, locals[2].as_ref().expect("result"), tag, &[]);
                    assert_eq!(runner.allocations - runner.deallocations, live + 2);
                }
            }
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
            assert_json_balanced(&runner);
        }
    }

    #[test]
    fn json_clone_is_independent_and_move_errors_are_internal() {
        let module = json_module();
        let mut runner = make_runner(&module, &[]);

        // Clone: a fresh three-allocation owner, independent of the
        // original and valid after the original is dropped.
        let engine = super::json::parse("{\"a\":[1,2]}").expect("valid JSON");
        let source = runner.allocate_json_value(engine);
        let source_id = json_value_id_of(&source);
        assert_eq!(runner.allocations, 3, "container + bytes + node table");
        assert_eq!(source.format_for_print(), "<handle>");
        let cloned = runner.clone_value(&source).expect("json clone");
        let clone_id = json_value_id_of(&cloned);
        assert_ne!(clone_id, source_id);
        assert_eq!(runner.allocations, 6, "clone counts its own three");
        assert_eq!(json_serialized(&runner, &source), "{\"a\":[1,2]}");
        assert_eq!(json_serialized(&runner, &cloned), "{\"a\":[1,2]}");
        runner.drop_value(source).expect("drop original");
        assert_eq!(runner.deallocations, 3, "drop releases three");
        assert_eq!(
            json_serialized(&runner, &cloned),
            "{\"a\":[1,2]}",
            "clone stays valid after the original is dropped"
        );
        runner.drop_value(cloned).expect("drop clone");
        assert_json_balanced(&runner);
        // A second drop of the retired owner is an internal error,
        // and cloning a forged handle allocates nothing.
        assert_internal(
            runner.drop_value(Value::Json(clone_id)),
            "double drop or invalid json value",
        );
        let before = runner.allocations;
        assert_internal(
            runner.clone_value(&Value::Json(999_999)).map(|_| ()),
            "invalid json value handle",
        );
        assert_eq!(runner.allocations, before);

        // Move errors at the MIR level: after a move, the source
        // local is empty, so a second move, a clone read and a drop
        // are all internal errors with no allocation change.
        let function = env_function(vec![
            env_local(Type::JsonValue),
            env_local(Type::JsonValue),
            env_local(Type::JsonValue),
        ]);
        let mut locals: Vec<Option<Value>> = vec![None, None, None];
        set_json_local(&mut runner, &mut locals, 0, "[1,2]");
        let move_instruction = |dest: usize, source: usize| Instruction {
            kind: InstructionKind::Move {
                dest: LocalId::from_index(dest),
                source: LocalId::from_index(source),
            },
            span: env_span(),
        };
        runner
            .exec_instruction(&function, &mut locals, &move_instruction(1, 0))
            .expect("first move");
        assert!(locals[0].is_none() && locals[1].is_some());
        let live = runner.allocations - runner.deallocations;
        assert_eq!(live, 3, "the moved owner is the only live allocation");
        assert_internal(
            runner.exec_instruction(&function, &mut locals, &move_instruction(2, 0)),
            "move from uninitialized/moved",
        );
        assert_internal(
            runner.exec_instruction(
                &function,
                &mut locals,
                &Instruction {
                    kind: InstructionKind::Clone {
                        dest: LocalId::from_index(2),
                        source: Operand::Local(LocalId::from_index(0)),
                    },
                    span: env_span(),
                },
            ),
            "uninitialized",
        );
        assert_internal(
            runner.exec_instruction(
                &function,
                &mut locals,
                &Instruction {
                    kind: InstructionKind::Drop {
                        local: LocalId::from_index(0),
                    },
                    span: env_span(),
                },
            ),
            "drop of uninitialized",
        );
        assert_eq!(
            runner.allocations - runner.deallocations,
            live,
            "rejected moves allocate and free nothing"
        );
        assert!(locals[2].is_none());
        runner.drop_value(take_local(&mut locals, 1)).unwrap();
        assert_json_balanced(&runner);
    }

    #[test]
    fn json_ops_reject_forged_calls_without_allocations_or_effects() {
        // Missing/extra arguments, wrong destination types and wrong
        // operand kinds are rejected before any allocation.
        {
            let module = json_module();
            let mut runner = make_runner(&module, &[]);
            let function = env_function(vec![
                env_local(Type::Enum(SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))),
                env_local(Type::primitive(Primitive::String)),
                env_local(Type::int()),
                env_local(Type::JsonValue),
                env_local(Type::bool()),
                env_local(Type::primitive(Primitive::String)),
                env_local(Type::Enum(SymbolId::from_index(JSON_EXTRACT_RESULT_SYMBOL))),
            ]);
            let mut locals: Vec<Option<Value>> =
                vec![None, None, Some(Value::Int(3)), None, None, None, None];
            let local = |index: usize| Operand::Local(LocalId::from_index(index));
            set_string_local(&mut runner, &mut locals, 1, "a");
            set_json_local(&mut runner, &mut locals, 3, "{}");
            let baseline = runner.allocations;

            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    None,
                    EnvOp::JsonParse,
                    vec![local(1)],
                ),
                "no destination",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(2),
                    EnvOp::JsonParse,
                    vec![local(1)],
                ),
                "is not a Result",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonParse,
                    vec![],
                ),
                "expects 1 argument",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonParse,
                    vec![local(3)],
                ),
                "needs a string text",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(6),
                    EnvOp::JsonField,
                    vec![local(3)],
                ),
                "expects 2 argument",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(6),
                    EnvOp::JsonField,
                    vec![local(1), local(1)],
                ),
                "needs a JSON value",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(6),
                    EnvOp::JsonField,
                    vec![local(3), local(2)],
                ),
                "needs a string key",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(6),
                    EnvOp::JsonAt,
                    vec![local(3), local(1)],
                ),
                "needs an int index",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(5),
                    EnvOp::JsonSerialize,
                    vec![local(1)],
                ),
                "needs a JSON value",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(2),
                    EnvOp::JsonSerialize,
                    vec![local(3)],
                ),
                "is not string",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(2),
                    EnvOp::JsonIsNull,
                    vec![local(3)],
                ),
                "is not bool",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonAsInt,
                    vec![local(3)],
                ),
                "wrong layout or copyability",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonAsString,
                    vec![local(3)],
                ),
                "Ok payload is not",
            );
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonField,
                    vec![local(3), local(1)],
                ),
                "has no Option payload",
            );

            assert_eq!(
                runner.allocations, baseline,
                "forged calls allocate nothing"
            );
            assert_eq!(runner.deallocations, 0);
            assert!(locals[0].is_none() && locals[5].is_none() && locals[6].is_none());
            assert!(
                locals[1].is_some() && locals[3].is_some(),
                "read operands stay live"
            );
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            runner.drop_value(take_local(&mut locals, 2)).unwrap();
            runner.drop_value(take_local(&mut locals, 3)).unwrap();
            assert_json_balanced(&runner);
        }

        // Missing or wrong canonical JsonError shapes are rejected
        // before the parse runs, even for valid input.
        for case in 0..6usize {
            let mut module = json_module();
            {
                let error_info = module
                    .enums
                    .iter_mut()
                    .find(|info| info.symbol == SymbolId::from_index(JSON_ERROR_SYMBOL))
                    .expect("json error enum");
                match case {
                    // Tag 0 lost its int payload.
                    0 => error_info.variants[0] = env_variant("InvalidSyntax", 0, &[]),
                    // A unit tag wrongly carries an int payload.
                    1 => {
                        error_info.variants[6] = env_variant("WrongKind", 6, &[Type::int()]);
                    }
                    // The last tag carries the wrong discriminant.
                    2 => error_info.variants[8] = env_variant("OutOfRange", 9, &[]),
                    3 => error_info.layout = Layout { size: 8, align: 8 },
                    4 => error_info.name = "JsonErr".to_owned(),
                    _ => {}
                }
            }
            if case == 5 {
                module
                    .enums
                    .retain(|info| info.symbol != SymbolId::from_index(JSON_ERROR_SYMBOL));
            }
            let needle = match case {
                0 => "JsonError variant 0 is not canonical",
                1 => "JsonError variant 6 is not canonical",
                2 => "JsonError variant 8 is not canonical",
                5 => "unknown JsonError enum",
                _ => "is not the canonical JsonError",
            };
            let mut runner = make_runner(&module, &[]);
            let function = env_function(vec![
                env_local(Type::Enum(SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))),
                env_local(Type::primitive(Primitive::String)),
            ]);
            let mut locals: Vec<Option<Value>> = vec![None, None];
            set_string_local(&mut runner, &mut locals, 1, "{}");
            let baseline = runner.allocations;
            assert_internal(
                env_call(
                    &mut runner,
                    &function,
                    &mut locals,
                    Some(0),
                    EnvOp::JsonParse,
                    vec![Operand::Local(LocalId::from_index(1))],
                ),
                needle,
            );
            assert_eq!(
                runner.allocations, baseline,
                "case {case} allocates nothing"
            );
            assert!(locals[0].is_none());
            runner.drop_value(take_local(&mut locals, 1)).unwrap();
            assert_json_balanced(&runner);
        }

        // Wrong Result/Option payloads and layouts are rejected.
        for case in 0..5usize {
            let mut module = json_module();
            match case {
                0 => {
                    let result = module
                        .enums
                        .iter_mut()
                        .find(|info| info.symbol == SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))
                        .expect("parse result enum");
                    result.variants[0] =
                        env_variant("Ok", 0, &[Type::primitive(Primitive::String)]);
                }
                1 => {
                    let result = module
                        .enums
                        .iter_mut()
                        .find(|info| info.symbol == SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))
                        .expect("parse result enum");
                    result.layout = Layout { size: 24, align: 8 };
                }
                2 => {
                    let result = module
                        .enums
                        .iter_mut()
                        .find(|info| info.symbol == SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))
                        .expect("parse result enum");
                    result.variants[1] = env_variant("Err", 1, &[Type::int()]);
                }
                3 => {
                    let option = module
                        .enums
                        .iter_mut()
                        .find(|info| info.symbol == SymbolId::from_index(JSON_OPTION_SYMBOL))
                        .expect("option enum");
                    option.variants[1] =
                        env_variant("Some", 1, &[Type::primitive(Primitive::String)]);
                }
                _ => {
                    let result = module
                        .enums
                        .iter_mut()
                        .find(|info| {
                            info.symbol == SymbolId::from_index(JSON_EXTRACT_RESULT_SYMBOL)
                        })
                        .expect("extract result enum");
                    result.variants[0] = env_variant("Ok", 0, &[Type::int()]);
                }
            }
            let mut runner = make_runner(&module, &[]);
            if case < 3 {
                let needle = match case {
                    0 => "Ok payload is not",
                    1 => "wrong layout or copyability",
                    _ => "no canonical JsonError payload",
                };
                let function = env_function(vec![
                    env_local(Type::Enum(SymbolId::from_index(JSON_PARSE_RESULT_SYMBOL))),
                    env_local(Type::primitive(Primitive::String)),
                ]);
                let mut locals: Vec<Option<Value>> = vec![None, None];
                set_string_local(&mut runner, &mut locals, 1, "{}");
                let baseline = runner.allocations;
                assert_internal(
                    env_call(
                        &mut runner,
                        &function,
                        &mut locals,
                        Some(0),
                        EnvOp::JsonParse,
                        vec![Operand::Local(LocalId::from_index(1))],
                    ),
                    needle,
                );
                assert_eq!(
                    runner.allocations, baseline,
                    "case {case} allocates nothing"
                );
                assert!(locals[0].is_none());
                runner.drop_value(take_local(&mut locals, 1)).unwrap();
            } else {
                let needle = if case == 3 {
                    "Option payload is not Option[JsonValue]"
                } else {
                    "has no Option payload"
                };
                let function = env_function(vec![
                    env_local(Type::Enum(SymbolId::from_index(JSON_EXTRACT_RESULT_SYMBOL))),
                    env_local(Type::JsonValue),
                    env_local(Type::primitive(Primitive::String)),
                ]);
                let mut locals: Vec<Option<Value>> = vec![None, None, None];
                set_json_local(&mut runner, &mut locals, 1, "{}");
                set_string_local(&mut runner, &mut locals, 2, "a");
                let baseline = runner.allocations;
                assert_internal(
                    env_call(
                        &mut runner,
                        &function,
                        &mut locals,
                        Some(0),
                        EnvOp::JsonField,
                        vec![
                            Operand::Local(LocalId::from_index(1)),
                            Operand::Local(LocalId::from_index(2)),
                        ],
                    ),
                    needle,
                );
                assert_eq!(
                    runner.allocations, baseline,
                    "case {case} allocates nothing"
                );
                assert!(locals[0].is_none());
                runner.drop_value(take_local(&mut locals, 1)).unwrap();
                runner.drop_value(take_local(&mut locals, 2)).unwrap();
            }
            assert_json_balanced(&runner);
        }
    }

    #[test]
    fn collection_clear_drops_list_elements_in_reverse_order() {
        let string_ty = Type::primitive(Primitive::String);
        let list_sym = SymbolId::from_index(0);
        let info = CollectionInfo {
            kind: CollectionKind::List,
            arguments: vec![string_ty],
        };
        let module = MirModule {
            structs: vec![MirStruct {
                symbol: list_sym,
                name: "List[string]".to_owned(),
                fields: Vec::new(),
                destruction_hook: None,
                copyable: false,
                collection: Some(info.clone()),
                layout: Layout { size: 8, align: 8 },
            }],
            enums: Vec::new(),
            functions: Vec::new(),
            tests: Vec::new(),
        };
        let mut runner = make_runner(&module, &[]);
        let first = runner.allocate(HeapObject::String("first".to_owned()));
        let second = runner.allocate(HeapObject::String("second".to_owned()));
        let third = runner.allocate(HeapObject::String("third".to_owned()));
        let collection = runner.allocate(HeapObject::Collection {
            info,
            elements: vec![
                Value::String(first),
                Value::String(second),
                Value::String(third),
            ],
            capacity: 4,
            states: Vec::new(),
            keys: Vec::new(),
            values: Vec::new(),
        });
        let function = MirFunction {
            symbol: Some(SymbolId::from_index(50)),
            name: "main".to_owned(),
            params: Vec::new(),
            locals: vec![MirLocal {
                ty: Type::Struct(list_sym),
                name: "list".to_owned(),
                span: Some(env_span()),
                mutable: true,
                is_param: false,
                is_borrowed: false,
                param_mode: ParamMode::Read,
            }],
            blocks: vec![BasicBlock {
                instructions: Vec::new(),
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: env_span(),
                },
                span: env_span(),
            }],
            return_type: Type::void(),
            span: env_span(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        };
        let mut locals = vec![Some(Value::Collection(collection))];
        runner
            .exec_collection_call(
                &function,
                &mut locals,
                None,
                CollectionOp::Clear,
                None,
                None,
                false,
                false,
                &[Operand::Local(LocalId::from_index(0))],
                &[Value::Collection(collection)],
                env_span(),
            )
            .expect("list clear succeeds");
        assert_eq!(
            runner.drop_trace,
            vec![third, second, first],
            "List.clear must drop elements last-to-first"
        );
        let fourth = runner.allocate(HeapObject::String("fourth".to_owned()));
        let fifth = runner.allocate(HeapObject::String("fifth".to_owned()));
        match runner.heap.get_mut(&collection) {
            Some(HeapObject::Collection {
                elements, capacity, ..
            }) => {
                assert_eq!(*capacity, 4, "clear keeps capacity for reuse");
                assert!(elements.is_empty(), "clear empties the list");
                elements.push(Value::String(fourth));
                elements.push(Value::String(fifth));
            }
            _ => panic!("cleared collection handle missing"),
        }
        runner.drop_trace.clear();
        runner
            .drop_value(Value::Collection(collection))
            .expect("refilled list drops");
        assert_eq!(
            runner.drop_trace,
            vec![collection, fifth, fourth],
            "List drop and List.clear must use the same reverse order"
        );
        assert!(runner.heap.is_empty());
    }
}
