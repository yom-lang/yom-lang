//! Minimal runtime for native Yom programs.
//!
//! `build.rs` compiles the small C ABI shim in `src/runtime.c` into a static
//! archive and this crate embeds those bytes in [`RUNTIME_ARCHIVE`]; the
//! driver materializes the archive and links it into native executables.
//! The shim exports printing helpers (`yom_print_bool`, `yom_print_int`,
//! `yom_print_uint`, `yom_print_f32`, `yom_print_f64`) and fatal helpers
//! (`yom_trap`, `yom_contract_trap`) with a versioned internal C ABI.
//!
//! No Rust `unsafe` is used in this crate. C ABI invariants are documented in
//! `src/runtime.c`: scalar arguments and a compiler-owned NUL-terminated
//! function-name string pointer for contract diagnostics. Fatal helpers flush
//! stdout/stderr and call `abort()`.
//!
//! The pure-Rust helpers below are reference formatting/message builders used
//! by host tests and diagnostics; the C shim mirrors their messages and the
//! canonical `%g` float format implemented in the interpreter.

use std::fmt::Write as _;

/// Internal runtime ABI version; must match the compiler's expectation.
pub const RUNTIME_ABI_VERSION: &str = "0.1.0";

/// The compiled static archive bytes for the Phase 1 runtime shim.
///
/// `yom-driver` writes these bytes to a temporary `libyom_runtime.a` and passes
/// it to the system linker. Embedding the archive avoids install-path lookups.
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
}

impl TrapCategory {
    /// Decodes the numeric category emitted by codegen.
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Overflow),
            2 => Some(Self::DivideByZero),
            3 => Some(Self::AssertionFailed),
            4 => Some(Self::Unreachable),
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

/// Formats an `f32` print argument using the canonical `%g` format.
pub fn format_f32(value: f32) -> String {
    format_float_g(value as f64)
}

/// Formats an `f64`/`float` print argument using the canonical `%g` format.
pub fn format_f64(value: f64) -> String {
    format_float_g(value)
}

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

/// Builds the fatal-error line for a violated contract clause.
///
/// `kind` is `0` for a precondition and `1` for a postcondition.
pub fn contract_message(kind: i64, function: &str, line: i64, column: i64) -> String {
    let clause = match kind {
        0 => "precondition",
        1 => "postcondition",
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
        format_f32, format_f64, format_int, format_uint, runtime_archive, trap_message,
    };

    #[test]
    fn formats_print_values() {
        assert_eq!(format_bool(0), "false");
        assert_eq!(format_bool(1), "true");
        assert_eq!(format_int(-42), "-42");
        assert_eq!(format_uint(u64::MAX), "18446744073709551615");
        assert_eq!(format_f32(1.5), "1.5");
        assert_eq!(format_f64(1.5), "1.5");
        assert_eq!(format_f64(3.75), "3.75");
        assert_eq!(format_f64(1_000_000.0), "1e+06");
        assert_eq!(format_f64(1.234_567_89), "1.23457");
        assert_eq!(format_f32(1.234_567_9), "1.23457");
        assert_eq!(format_f64(0.000_1), "0.0001");
        assert_eq!(format_f64(0.000_01), "1e-05");
        assert_eq!(format_f64(-0.000_012_345_678), "-1.23457e-05");
        assert_eq!(format_f64(123_456.0), "123456");
        assert_eq!(format_f64(1_234_567.0), "1.23457e+06");
        assert_eq!(format_f64(-0.0), "-0");
        assert_eq!(format_f64(f64::INFINITY), "inf");
        assert_eq!(format_f64(f64::NEG_INFINITY), "-inf");
        assert_eq!(format_f64(f64::NAN), "nan");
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
        assert_eq!(TrapCategory::from_code(99), None);
        assert_eq!(TrapCategory::Overflow.message(), "integer overflow");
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
    }

    #[test]
    fn embeds_a_static_archive_with_runtime_symbols() {
        assert_eq!(RUNTIME_ABI_VERSION, "0.1.0");
        let archive = runtime_archive();
        assert_eq!(archive, RUNTIME_ARCHIVE);
        assert!(archive.starts_with(b"!<arch>\n"), "ar archive magic");
        for symbol in [
            b"yom_print_bool".as_slice(),
            b"yom_print_int".as_slice(),
            b"yom_print_uint".as_slice(),
            b"yom_print_f32".as_slice(),
            b"yom_print_f64".as_slice(),
            b"yom_trap".as_slice(),
            b"yom_contract_trap".as_slice(),
        ] {
            assert!(
                archive.windows(symbol.len()).any(|window| window == symbol),
                "runtime archive should mention {}",
                String::from_utf8_lossy(symbol)
            );
        }
    }
}
