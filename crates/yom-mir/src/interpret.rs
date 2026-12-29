//! Reference MIR interpreter: an independent execution oracle for verified
//! MIR. It captures stdout, reports traps with source spans and enforces step
//! and recursion limits to protect host tests.

use std::collections::HashMap;
use std::ffi::OsString;

use yom_hir::{CallTarget, UnaryOp};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{
    ArithmeticError, ArithmeticOp, ArrayElement, ConstValue, Primitive, Type, checked_binary,
    checked_neg,
};

use crate::ir::{
    BinaryOp, ContractTrapInput, Instruction, InstructionKind, MAX_CONTRACT_DETAIL_LINE_BYTES,
    MirFunction, MirModule, Operand, TrapKind,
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
        self.run_main_with_input_and_details(module, &mut std::io::empty(), mode, &[])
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
        self.run_main_with_input_and_details(module, input, DetailMode::Off, &[])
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
    /// accounting is unchanged. The stdin stream is
    /// deterministically empty, exactly as for `run_main`.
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
        )
        .0
    }

    fn run_main_with_input_and_details(
        &self,
        module: &VerifiedMir,
        input: &mut dyn std::io::Read,
        detail_mode: DetailMode,
        arguments: &[OsString],
    ) -> (ExecutionResult, Option<ContractDetail>) {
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
        let mut runner = Runner::with_input(
            module,
            self.step_limit,
            self.recursion_limit,
            Box::new(Borrowed(input)),
            detail_mode,
            arguments,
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
        // frees its snapshot on the normal-return path first. The
        // snapshot id is created by this runner and never handed to
        // Yom code, so release can only fail on internal corruption.
        if let Some(snapshot) = runner.startup_arguments.take()
            && runner.drop_value(Value::Arguments(snapshot)).is_err()
        {
            outcome = ExecutionOutcome::InternalError(
                "startup argument snapshot release failed".to_owned(),
            );
        }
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
    /// Owned sealed `Arguments` handle (ADR-029): an ordered vector
    /// of native argument units, excluding the executable.
    Arguments(u64),
    /// Owned sealed `ProcessOutput` handle (ADR-029): independent
    /// stdout/stderr byte streams plus a termination record.
    ProcessOutput(u64),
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
    /// Sealed `Arguments` storage (ADR-029): one owned entry per
    /// native argument, in order. Entries are stored as native units
    /// without decoding; strict text validation belongs to the
    /// materialization boundary, never to startup.
    Arguments {
        entries: Vec<OsString>,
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
            | Self::Arguments(_)
            | Self::ProcessOutput(_) => "<handle>".to_owned(),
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
/// malformed UTF-8 or an embedded NUL is `InvalidText`.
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
            Ok(text) if !payload.contains(&0) => Ok(text.to_owned()),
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

#[derive(Debug)]
enum RunError {
    Trap {
        kind: TrapKind,
        span: Option<SourceSpan>,
    },
    StepLimit,
    RecursionLimit,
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
    /// The injected native startup snapshot (ADR-029): a tracked
    /// sealed `Arguments` heap object holding the caller's argument
    /// units, or `None` when the run injected no arguments (the
    /// default for every ordinary entry point, including tests).
    /// Captured undecoded at runner creation — one container
    /// allocation plus one per argument, mirroring the native
    /// startup snapshot — and released before the leak check so an
    /// injected run balances exactly like the native entry wrapper.
    startup_arguments: Option<u64>,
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
            startup_arguments: None,
        };
        runner.startup_arguments = runner.capture_startup_arguments(arguments);
        runner
    }

    /// Captures the caller's injected native argument units as the
    /// tracked startup snapshot (ADR-029): the tail after the
    /// executable, exactly as supplied, with no host argv read and
    /// no text validation at startup. An empty injection allocates
    /// nothing and captures no snapshot.
    fn capture_startup_arguments(&mut self, arguments: &[OsString]) -> Option<u64> {
        if arguments.is_empty() {
            return None;
        }
        Some(self.allocate_arguments(arguments.to_vec()))
    }

    /// Allocates one sealed `Arguments` container for `entries`:
    /// the container allocation plus one tracked allocation per
    /// owned entry, mirroring native descriptor storage.
    fn allocate_arguments(&mut self, entries: Vec<OsString>) -> u64 {
        self.allocations += entries.len() as u64;
        self.allocate(HeapObject::Arguments { entries })
    }

    /// Allocates one sealed `ProcessOutput` container: the
    /// container allocation plus one tracked capacity allocation
    /// per non-empty captured stream, mirroring native buffer
    /// storage. Empty streams own no capacity allocation.
    fn allocate_process_output(
        &mut self,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        signaled: bool,
        code: i64,
    ) -> Value {
        self.allocations += u64::from(!stdout.is_empty()) + u64::from(!stderr.is_empty());
        Value::ProcessOutput(self.allocate(HeapObject::ProcessOutput {
            stdout,
            stderr,
            signaled,
            code,
        }))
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
                let capacity = if bytes.is_empty() {
                    0
                } else {
                    let mut capacity = 8usize;
                    while capacity < bytes.len() {
                        capacity = capacity.checked_mul(2).ok_or_else(|| {
                            RunError::Internal("buffer clone capacity overflow".to_owned())
                        })?;
                    }
                    self.allocations += 1;
                    capacity
                };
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
                let new_id = self.allocate_arguments(entries);
                Ok(Value::Arguments(new_id))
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
        }
    }

    fn drop_value(&mut self, value: Value) -> Result<(), RunError> {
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
                // One deallocation per owned entry plus the container.
                self.deallocations += entries.len() as u64 + 1;
                Ok(())
            }
            Value::ProcessOutput(id) => {
                let Some(HeapObject::ProcessOutput { stdout, stderr, .. }) = self.heap.remove(&id)
                else {
                    return Err(RunError::Internal(format!(
                        "double drop or invalid process output handle {id}"
                    )));
                };
                // Container plus one capacity deallocation per
                // non-empty captured stream, mirroring allocation.
                self.deallocations +=
                    1 + u64::from(!stdout.is_empty()) + u64::from(!stderr.is_empty());
                Ok(())
            }
        }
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
            function: function.name.clone(),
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
                    CallTarget::Function(symbol) => {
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
                        // Copy `mut` parameters back into the caller's
                        // argument locals on normal return (the native
                        // backend achieves the same copy-in/copy-out
                        // through a slot pointer; see codegen docs).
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
                    }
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
                        let (length, capacity) = match self.heap.get(&id) {
                            Some(HeapObject::Buffer { bytes, capacity }) => {
                                (bytes.len(), *capacity)
                            }
                            _ => {
                                return Err(RunError::Internal("invalid buffer handle".to_owned()));
                            }
                        };
                        let needed = length
                            .checked_add(1)
                            .ok_or_else(|| self.trap(TrapKind::AllocationFailed, span))?;
                        if needed > 1_000_000_000 {
                            return Err(self.trap(TrapKind::AllocationFailed, span));
                        }
                        if needed > capacity {
                            let mut new_capacity = if capacity == 0 { 8 } else { capacity };
                            while new_capacity < needed {
                                new_capacity = new_capacity
                                    .checked_mul(2)
                                    .filter(|value| *value <= 1_000_000_000)
                                    .ok_or_else(|| self.trap(TrapKind::AllocationFailed, span))?;
                            }
                            // yom_buffer_reserve allocates new storage and frees
                            // the previous storage when growing.
                            self.allocations += 1;
                            if capacity > 0 {
                                self.deallocations += 1;
                            }
                            match self.heap.get_mut(&id) {
                                Some(HeapObject::Buffer { capacity, .. }) => {
                                    *capacity = new_capacity;
                                }
                                _ => {
                                    return Err(RunError::Internal(
                                        "invalid buffer handle".to_owned(),
                                    ));
                                }
                            }
                        }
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
                        let Some(Value::Int(value)) = values.first() else {
                            return Err(RunError::Internal("to_string needs an int".to_owned()));
                        };
                        let id = self.allocate(HeapObject::String(value.to_string()));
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
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|s| !s.contains('\0'))
            .unwrap_or_default()
            .to_owned();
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
    use crate::ir::MirModule;
    use std::ffi::OsString;
    use yom_types::ConstValue;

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
        let injected = ["a b", "", "雪"].map(OsString::from);
        let mut runner = make_runner(&module, &injected);
        let snapshot = runner
            .startup_arguments
            .expect("non-empty injection captures a snapshot");
        // One container allocation plus one per injected argument.
        assert_eq!(runner.allocations, 4);

        let cloned = runner
            .clone_value(&Value::Arguments(snapshot))
            .expect("arguments clone");
        let Value::Arguments(clone_id) = cloned else {
            panic!("clone must stay an arguments owner");
        };
        assert_ne!(clone_id, snapshot);
        assert_eq!(runner.allocations, 8);

        // Growing the clone's storage leaves the original untouched.
        match runner.heap.get_mut(&clone_id) {
            Some(HeapObject::Arguments { entries }) => entries[0].push("!"),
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
        assert_eq!(runner.deallocations, 4);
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
    fn sealed_arguments_default_and_invalid_injections() {
        let module = empty_module();
        // The default injection is empty and allocates nothing.
        let defaulted = make_runner(&module, &[]);
        assert!(defaulted.startup_arguments.is_none());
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
        let snapshot = runner
            .startup_arguments
            .expect("non-empty injection captures a snapshot");
        match runner.heap.get(&snapshot) {
            Some(HeapObject::Arguments { entries }) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0], invalid);
            }
            _ => panic!("snapshot object missing"),
        }
        runner
            .drop_value(Value::Arguments(snapshot))
            .expect("release snapshot");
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
        // Container plus the non-empty stdout capacity allocation.
        assert_eq!(runner.allocations, 2);

        let cloned = runner
            .clone_value(&Value::ProcessOutput(original))
            .expect("process output clone");
        let Value::ProcessOutput(clone_id) = cloned else {
            panic!("clone must stay a process output owner");
        };
        assert_ne!(clone_id, original);
        assert_eq!(runner.allocations, 4);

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
        assert_eq!(runner.deallocations, 2);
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
        assert_eq!(runner.allocations, runner.deallocations + 1);
        let cloned = runner.clone_value(&exited).expect("process output clone");
        runner.drop_value(exited).expect("drop original");
        runner.drop_value(cloned).expect("drop clone");
        assert_eq!(runner.allocations, runner.deallocations);
        assert!(runner.heap.is_empty());
    }
}
