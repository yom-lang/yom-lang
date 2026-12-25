use std::fmt;

/// A stable diagnostic code such as `E2001`.
///
/// Codes are part of the compiler's observable interface: once published a
/// code keeps its meaning and is never reused. By convention a code is an
/// uppercase letter followed by four digits (for example `E0001`, `E2001`).
///
/// The Phase 0 catalog:
///
/// | Code | Constant | Meaning |
/// |---|---|---|
/// | `E0001` | [`UNIMPLEMENTED_COMMAND`](Self::UNIMPLEMENTED_COMMAND) | Recognized CLI command not implemented in this compiler build |
/// | `E0002` | [`INVALID_CLI_USAGE`](Self::INVALID_CLI_USAGE) | Invalid command-line invocation |
/// | `E0100` | [`SOURCE_NOT_FOUND`](Self::SOURCE_NOT_FOUND) | Source file does not exist |
/// | `E0101` | [`SOURCE_READ_FAILED`](Self::SOURCE_READ_FAILED) | Source file could not be read |
/// | `E0102` | [`SOURCE_INVALID_UTF8`](Self::SOURCE_INVALID_UTF8) | Source file is not valid UTF-8 |
///
/// Proposed ranges for later phases: `E0xxx` driver/CLI/source loading,
/// `E1xxx` lexer/parser, `E2xxx` types/ownership (`E2001` stays reserved for
/// "use after move" as shown in `docs/DIAGNOSTICS.md`), `E9xxx` internal
/// compiler errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DiagnosticCode(&'static str);

impl DiagnosticCode {
    /// Recognized CLI command is not implemented in this compiler build.
    pub const UNIMPLEMENTED_COMMAND: Self = Self::new("E0001");
    /// Invalid command-line invocation (unknown command, option or argument).
    pub const INVALID_CLI_USAGE: Self = Self::new("E0002");
    /// Source file does not exist.
    pub const SOURCE_NOT_FOUND: Self = Self::new("E0100");
    /// Source file exists but could not be read.
    pub const SOURCE_READ_FAILED: Self = Self::new("E0101");
    /// Source file bytes are not valid UTF-8.
    pub const SOURCE_INVALID_UTF8: Self = Self::new("E0102");

    /// Creates a diagnostic code from a static string.
    ///
    /// No format validation is performed; callers must use the catalog
    /// constants above or follow the same `Letter` + four digits convention
    /// for new stable codes.
    pub const fn new(code: &'static str) -> Self {
        Self(code)
    }

    /// Returns the code as it appears in human and JSON output.
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::DiagnosticCode;

    const PHASE_0_CATALOG: [DiagnosticCode; 5] = [
        DiagnosticCode::UNIMPLEMENTED_COMMAND,
        DiagnosticCode::INVALID_CLI_USAGE,
        DiagnosticCode::SOURCE_NOT_FOUND,
        DiagnosticCode::SOURCE_READ_FAILED,
        DiagnosticCode::SOURCE_INVALID_UTF8,
    ];

    #[test]
    fn phase_0_codes_follow_the_code_format() {
        for code in PHASE_0_CATALOG {
            let text = code.as_str();
            assert_eq!(text.len(), 5, "code {text:?} must be five characters");
            assert!(text.starts_with('E'), "code {text:?} must start with E");
            assert!(
                text[1..].bytes().all(|byte| byte.is_ascii_digit()),
                "code {text:?} must end with four digits"
            );
        }
    }

    #[test]
    fn phase_0_codes_are_unique() {
        let unique: HashSet<&str> = PHASE_0_CATALOG.iter().map(|code| code.as_str()).collect();
        assert_eq!(unique.len(), PHASE_0_CATALOG.len());
    }

    #[test]
    fn documented_example_code_round_trips() {
        let code = DiagnosticCode::new("E2001");
        assert_eq!(code.as_str(), "E2001");
        assert_eq!(code.to_string(), "E2001");
        assert_eq!(DiagnosticCode::UNIMPLEMENTED_COMMAND.to_string(), "E0001");
    }
}
