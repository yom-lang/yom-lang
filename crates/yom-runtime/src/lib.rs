//! Minimal runtime for native Yom programs.
//!
//! `build.rs` compiles the small C ABI shim in `src/runtime.c` into a static
//! archive and this crate embeds those bytes in [`RUNTIME_ARCHIVE`]; the
//! driver materializes the archive and links it into native executables.
//! The shim exports startup stream setup (`yom_runtime_init`, ADR-026:
//! generated Windows main/test wrappers and Windows C probes call
//! `void yom_runtime_init(void)` first, before any I/O, so the CRT
//! streams are binary on MSVC), printing helpers (`yom_print_bool`,
//! `yom_print_int`, `yom_print_uint`, `yom_print_f32`, `yom_print_f64`),
//! fatal helpers (`yom_trap`, `yom_contract_trap`,
//! `yom_contract_trap_details` (ADR-025, P3.33), `yom_assert_int`
//! (ADR-027, P3.40)), the Phase 2 allocator
//! and leak-check interface (`yom_alloc`, `yom_free`, `yom_alloc_count`,
//! `yom_free_count`, `yom_live_allocations`, `yom_check_leaks`), the raw
//! owned startup argument snapshot (ADR-029: `yom_startup_capture`,
//! `yom_startup_count`, `yom_startup_at`, `yom_startup_length`,
//! `yom_startup_release`, an internal C ABI between the generated
//! `main`/`wmain` wrapper and this shim, not a Yom builtin), owned
//! string helpers, dynamic buffer helpers, sealed-owner storage
//! helpers (`yom_arguments_*`, `yom_process_output_*`; ADR-029 sealed
//! storage checkpoint: tracked `Arguments`/`ProcessOutput` containers
//! reached from generated code only through descriptor clone/drop
//! leaves 6/7 in this checkpoint, plus `yom_arguments_from_startup`,
//! which strictly validates the whole raw snapshot before allocating
//! and returns NULL with no partial list on invalid text), the
//! production OS adapters (`yom_env_get`, `yom_fs_read_text`,
//! `yom_fs_write_text`; P5.11/P5.13: borrowed UTF-8 inputs, one newly
//! owned string through `out` on a successful lookup/read, -1 for
//! success, -2 only for an absent environment name, otherwise the
//! exact nonnegative EnvError/FileError tag, with `*out` cleared on
//! absence and failure), the production JSON adapters
//! (`yom_json_parse`, `yom_json_serialize`, `yom_json_field`,
//! `yom_json_at`, `yom_json_as_string`, `yom_json_as_int`,
//! `yom_json_as_bool`, `yom_json_is_null`, plus `yom_json_clone` /
//! `yom_json_drop`; P5.15/ADR-030/D-A4-3: borrowed validated UTF-8
//! text, -1 for success and otherwise the exact nonnegative
//! JsonError tag for the fallible operations, exactly three tracked
//! allocations per owned `JsonValue` and descriptor leaf kind 8), the
//! production and interactive process adapters (P5.14/ADR-031: the
//! `yom_process_run` family plus the `yom_process_spawn` /
//! `yom_process_pump` child owner released by `yom_child_drop`),
//! and descriptor-driven aggregate
//! clone/drop helpers with a versioned internal C ABI. The
//! MSVC build archives to `yom_runtime.lib` and links `/MT`
//! consistently; the Linux build keeps `libyom_runtime.a`.
//!
//! The [`target`] module reports the triple this archive was built for so
//! the driver can reject a mismatched selected target before linking.
//!
//! No Rust `unsafe` is used in this crate. C ABI invariants are documented in
//! `src/runtime.c`: scalar arguments, a compiler-owned NUL-terminated
//! function-name string pointer for contract diagnostics, and (ADR-029)
//! the CRT-owned native argv pointer array the generated entry wrapper
//! hands to `yom_startup_capture`, which copies it into owned storage.
//! Fatal helpers flush
//! stdout/stderr and terminate immediately through the one shared C
//! helper: `abort()` on Linux, `_exit(1)` on MSVC (ADR-026).
//!
//! The pure-Rust helpers below are reference integer/boolean formatting and
//! message builders used by host tests and diagnostics; the C shim mirrors
//! their messages. Canonical `%g` float formatting lives in the C shim and is
//! implemented independently by the MIR interpreter; the native/interpreter
//! differential tests keep the two in sync.

pub mod target;

use std::fmt::Write as _;

/// Internal runtime ABI version; must match the compiler's expectation.
pub const RUNTIME_ABI_VERSION: &str = "0.1.0";

/// The compiled static archive bytes for the Phase 1 runtime shim.
///
/// `yom-driver` writes these bytes to a temporary runtime archive
/// (`libyom_runtime.a` on Linux, `yom_runtime.lib` under MSVC) and passes
/// it to the system linker. Embedding the archive avoids install-path lookups.
#[cfg(all(windows, target_env = "msvc"))]
pub const RUNTIME_ARCHIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/yom_runtime.lib"));

/// See the MSVC variant above; every other target embeds the `cc`/`ar`
/// archive built by `build.rs`.
#[cfg(not(all(windows, target_env = "msvc")))]
pub const RUNTIME_ARCHIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/libyom_runtime.a"));

/// Returns the compiled static runtime archive bytes.
pub fn runtime_archive() -> &'static [u8] {
    RUNTIME_ARCHIVE
}

/// Numeric trap category passed by generated code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapCategory {
    /// Checked integer overflow/underflow.
    Overflow,
    /// Division or remainder by zero.
    DivideByZero,
    /// An `assert` condition was false.
    AssertionFailed,
    /// Control reached an unreachable block.
    Unreachable,
    /// Array or buffer index was out of bounds.
    BoundsCheck,
    /// Heap allocation or size arithmetic failed.
    AllocationFailed,
    /// A structure or loop invariant predicate failed.
    InvariantFailed,
}

impl TrapCategory {
    /// Decodes the numeric category emitted by codegen.
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Overflow),
            2 => Some(Self::DivideByZero),
            3 => Some(Self::AssertionFailed),
            4 => Some(Self::Unreachable),
            5 => Some(Self::BoundsCheck),
            6 => Some(Self::AllocationFailed),
            7 => Some(Self::InvariantFailed),
            _ => None,
        }
    }

    /// Returns the human-readable failure category.
    pub const fn message(self) -> &'static str {
        match self {
            Self::Overflow => "integer overflow",
            Self::DivideByZero => "division by zero",
            Self::AssertionFailed => "assertion failed",
            Self::Unreachable => "unreachable code reached",
            Self::BoundsCheck => "index out of bounds",
            Self::AllocationFailed => "allocation failed",
            Self::InvariantFailed => "invariant failed",
        }
    }
}

/// Formats a boolean print argument.
pub fn format_bool(value: i64) -> &'static str {
    if value == 0 { "false" } else { "true" }
}

/// Formats a signed integer print argument.
pub fn format_int(value: i64) -> String {
    value.to_string()
}

/// Formats an unsigned integer print argument.
pub fn format_uint(value: u64) -> String {
    value.to_string()
}

/// Builds the fatal-error line for a numeric trap.
pub fn trap_message(kind: i64, line: i64, column: i64) -> String {
    match TrapCategory::from_code(kind) {
        Some(category) => format!(
            "fatal error: {} at line {line}, column {column}",
            category.message()
        ),
        None => {
            let mut output = String::new();
            let _ = write!(
                output,
                "fatal error: unknown trap {kind} at line {line}, column {column}"
            );
            output
        }
    }
}

/// Builds the stdout detail line printed by a failing bundled
/// `std.testing` integer assertion (ADR-027, P3.40) before the
/// assertion trap fires at the caller's position. `invert` selects
/// the not-equal helper: an equality failure reports
/// `expected {expected}`, an inequality failure reports
/// `expected different from {expected}`. The interpreter and the C
/// shim format this same line; signed extrema print through the
/// plain decimal conversion without negation.
pub fn testing_assertion_detail(actual: i64, expected: i64, invert: bool) -> String {
    if invert {
        format!("testing assertion failed: actual {actual}, expected different from {expected}")
    } else {
        format!("testing assertion failed: actual {actual}, expected {expected}")
    }
}

/// Builds the fatal-error line for a violated contract clause.
///
/// `kind` is `0` for a precondition and `1` for a postcondition.
pub fn contract_message(kind: i64, function: &str, line: i64, column: i64) -> String {
    let clause = match kind {
        0 => "precondition",
        1 => "postcondition",
        2 => "invariant",
        _ => "contract clause",
    };
    let mut output = String::new();
    if function.is_empty() {
        let _ = write!(
            output,
            "fatal error: {clause} failed at line {line}, column {column}"
        );
    } else {
        let _ = write!(
            output,
            "fatal error: {clause} failed in function `{function}` at line {line}, column {column}"
        );
    }
    output
}

#[cfg(test)]
mod tests {
    use super::{
        RUNTIME_ABI_VERSION, RUNTIME_ARCHIVE, TrapCategory, contract_message, format_bool,
        format_int, format_uint, runtime_archive, testing_assertion_detail, trap_message,
    };

    #[test]
    fn formats_print_values() {
        assert_eq!(format_bool(0), "false");
        assert_eq!(format_bool(1), "true");
        assert_eq!(format_int(-42), "-42");
        assert_eq!(format_int(i64::MIN), "-9223372036854775808");
        assert_eq!(format_int(i64::MAX), "9223372036854775807");
        assert_eq!(format_int(0), "0");
        assert_eq!(format_uint(u64::MAX), "18446744073709551615");
    }

    #[test]
    fn decodes_trap_categories() {
        assert_eq!(TrapCategory::from_code(1), Some(TrapCategory::Overflow));
        assert_eq!(TrapCategory::from_code(2), Some(TrapCategory::DivideByZero));
        assert_eq!(
            TrapCategory::from_code(3),
            Some(TrapCategory::AssertionFailed)
        );
        assert_eq!(TrapCategory::from_code(4), Some(TrapCategory::Unreachable));
        assert_eq!(TrapCategory::from_code(5), Some(TrapCategory::BoundsCheck));
        assert_eq!(
            TrapCategory::from_code(6),
            Some(TrapCategory::AllocationFailed)
        );
        assert_eq!(
            TrapCategory::from_code(7),
            Some(TrapCategory::InvariantFailed)
        );
        assert_eq!(TrapCategory::from_code(99), None);
        assert_eq!(TrapCategory::Overflow.message(), "integer overflow");
        assert_eq!(TrapCategory::BoundsCheck.message(), "index out of bounds");
        assert_eq!(
            TrapCategory::AllocationFailed.message(),
            "allocation failed"
        );
        assert_eq!(TrapCategory::InvariantFailed.message(), "invariant failed");
    }

    #[test]
    fn builds_trap_and_contract_messages() {
        assert_eq!(
            trap_message(1, 3, 5),
            "fatal error: integer overflow at line 3, column 5"
        );
        assert_eq!(
            trap_message(2, 4, 9),
            "fatal error: division by zero at line 4, column 9"
        );
        assert_eq!(
            trap_message(3, 1, 5),
            "fatal error: assertion failed at line 1, column 5"
        );
        assert_eq!(
            trap_message(4, 9, 1),
            "fatal error: unreachable code reached at line 9, column 1"
        );
        assert!(trap_message(77, 1, 2).contains("unknown trap 77"));
        assert_eq!(
            contract_message(0, "withdraw", 2, 5),
            "fatal error: precondition failed in function `withdraw` at line 2, column 5"
        );
        assert_eq!(
            contract_message(1, "f", 8, 12),
            "fatal error: postcondition failed in function `f` at line 8, column 12"
        );
        assert_eq!(
            contract_message(9, "", 1, 1),
            "fatal error: contract clause failed at line 1, column 1"
        );
        assert_eq!(
            contract_message(2, "Guard.bump", 3, 5),
            "fatal error: invariant failed in function `Guard.bump` at line 3, column 5"
        );
    }

    #[test]
    fn formats_testing_assertion_details() {
        assert_eq!(
            testing_assertion_detail(3, 4, false),
            "testing assertion failed: actual 3, expected 4"
        );
        assert_eq!(
            testing_assertion_detail(3, 3, true),
            "testing assertion failed: actual 3, expected different from 3"
        );
        assert_eq!(
            testing_assertion_detail(i64::MIN, i64::MAX, false),
            "testing assertion failed: actual -9223372036854775808, \
             expected 9223372036854775807"
        );
        assert_eq!(
            testing_assertion_detail(-7, -7, true),
            "testing assertion failed: actual -7, expected different from -7"
        );
    }

    #[test]
    fn embeds_a_static_archive_with_runtime_symbols() {
        assert_eq!(RUNTIME_ABI_VERSION, "0.1.0");
        let archive = runtime_archive();
        assert_eq!(archive, RUNTIME_ARCHIVE);
        assert!(archive.starts_with(b"!<arch>\n"), "ar archive magic");
        for symbol in [
            b"yom_runtime_init".as_slice(),
            b"yom_print_bool".as_slice(),
            b"yom_print_int".as_slice(),
            b"yom_print_uint".as_slice(),
            b"yom_print_f32".as_slice(),
            b"yom_print_f64".as_slice(),
            b"yom_trap".as_slice(),
            b"yom_assert_int".as_slice(),
            b"yom_contract_trap".as_slice(),
            b"yom_contract_trap_details".as_slice(),
            b"yom_alloc".as_slice(),
            b"yom_free".as_slice(),
            b"yom_alloc_count".as_slice(),
            b"yom_free_count".as_slice(),
            b"yom_live_allocations".as_slice(),
            b"yom_check_leaks".as_slice(),
            b"yom_startup_capture".as_slice(),
            b"yom_startup_count".as_slice(),
            b"yom_startup_at".as_slice(),
            b"yom_startup_length".as_slice(),
            b"yom_startup_release".as_slice(),
            b"yom_string_new".as_slice(),
            b"yom_int_to_string".as_slice(),
            b"yom_monotonic_ns".as_slice(),
            b"yom_unix_ns".as_slice(),
            b"yom_read_line".as_slice(),
            b"yom_string_byte_at".as_slice(),
            b"yom_string_slice".as_slice(),
            b"yom_write_stream".as_slice(),
            b"yom_env_get".as_slice(),
            b"yom_fs_read_text".as_slice(),
            b"yom_fs_write_text".as_slice(),
            b"yom_decode_utf8".as_slice(),
            b"yom_encode_utf8".as_slice(),
            b"yom_string_concat".as_slice(),
            b"yom_buffer_new".as_slice(),
            b"yom_buffer_push".as_slice(),
            b"yom_arguments_from_startup".as_slice(),
            b"yom_arguments_new".as_slice(),
            b"yom_arguments_drop".as_slice(),
            b"yom_arguments_clone".as_slice(),
            b"yom_arguments_append".as_slice(),
            b"yom_arguments_count".as_slice(),
            b"yom_arguments_at".as_slice(),
            b"yom_process_output_new".as_slice(),
            b"yom_process_output_drop".as_slice(),
            b"yom_process_output_clone".as_slice(),
            b"yom_process_output_stdout".as_slice(),
            b"yom_process_output_stderr".as_slice(),
            b"yom_process_output_termination_kind".as_slice(),
            b"yom_process_output_termination_value".as_slice(),
            b"yom_process_spawn".as_slice(),
            b"yom_process_pump".as_slice(),
            b"yom_process_stdout_chunk".as_slice(),
            b"yom_process_stderr_chunk".as_slice(),
            b"yom_process_close_stdin".as_slice(),
            b"yom_process_exited".as_slice(),
            b"yom_process_done".as_slice(),
            b"yom_process_finish".as_slice(),
            b"yom_process_cancel".as_slice(),
            b"yom_process_stdin_closed".as_slice(),
            b"yom_child_drop".as_slice(),
            b"yom_json_parse".as_slice(),
            b"yom_json_serialize".as_slice(),
            b"yom_json_field".as_slice(),
            b"yom_json_at".as_slice(),
            b"yom_json_as_string".as_slice(),
            b"yom_json_as_int".as_slice(),
            b"yom_json_as_bool".as_slice(),
            b"yom_json_is_null".as_slice(),
            b"yom_json_clone".as_slice(),
            b"yom_json_drop".as_slice(),
            b"yom_drop_value".as_slice(),
            b"yom_clone_value".as_slice(),
        ] {
            assert!(
                archive.windows(symbol.len()).any(|window| window == symbol),
                "runtime archive should mention {}",
                String::from_utf8_lossy(symbol)
            );
        }
    }
}
