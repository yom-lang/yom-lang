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
/// | `E0003` | [`UNSUPPORTED_EXECUTION`](Self::UNSUPPORTED_EXECUTION) | Execution path cannot run this construct (interpreter foreign calls) |
/// | `E0100` | [`SOURCE_NOT_FOUND`](Self::SOURCE_NOT_FOUND) | Source file does not exist |
/// | `E0101` | [`SOURCE_READ_FAILED`](Self::SOURCE_READ_FAILED) | Source file could not be read |
/// | `E0102` | [`SOURCE_INVALID_UTF8`](Self::SOURCE_INVALID_UTF8) | Source file is not valid UTF-8 |
/// | `E0105` | [`PROJECT_CREATION_FAILED`](Self::PROJECT_CREATION_FAILED) | `yom new` could not create the project files |
/// | `E0106` | [`HOST_LINKER_UNAVAILABLE`](Self::HOST_LINKER_UNAVAILABLE) | Host C linker/toolchain could not be found, initialized, or launched |
///
/// Phase 1 adds the lexer/parser (`E1xxx`), name/type (`E2xxx`), driver
/// (`E0103`-`E0106`) and internal (`E9xxx`) codes documented in
/// `docs/ADR-004.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DiagnosticCode(&'static str);

impl DiagnosticCode {
    /// Recognized CLI command is not implemented in this compiler build.
    pub const UNIMPLEMENTED_COMMAND: Self = Self::new("E0001");
    /// Invalid command-line invocation (unknown command, option or argument).
    pub const INVALID_CLI_USAGE: Self = Self::new("E0002");
    /// Execution cannot run this construct on this path (for example a
    /// native foreign call in the reference interpreter, ADR-034).
    pub const UNSUPPORTED_EXECUTION: Self = Self::new("E0003");
    /// Source file does not exist.
    pub const SOURCE_NOT_FOUND: Self = Self::new("E0100");
    /// Source file exists but could not be read.
    pub const SOURCE_READ_FAILED: Self = Self::new("E0101");
    /// Source file bytes are not valid UTF-8.
    pub const SOURCE_INVALID_UTF8: Self = Self::new("E0102");
    /// Build or run requested but the module has no entry point `main`.
    pub const MISSING_ENTRY_POINT: Self = Self::new("E0103");
    /// Build output path identifies the loaded source file (alias, link or identity).
    pub const OUTPUT_ALIASES_SOURCE: Self = Self::new("E0104");
    /// `yom new` could not create the project directory or a starter file.
    pub const PROJECT_CREATION_FAILED: Self = Self::new("E0105");
    /// Host C linker/toolchain could not be found, initialized, or launched.
    pub const HOST_LINKER_UNAVAILABLE: Self = Self::new("E0106");

    /// Invalid character or raw NUL byte in source.
    pub const INVALID_CHARACTER: Self = Self::new("E1001");
    /// Tab character used where the language forbids tabs.
    pub const TAB_CHARACTER: Self = Self::new("E1002");
    /// Indentation is not a multiple of four spaces / not a four-space step.
    pub const INVALID_INDENTATION: Self = Self::new("E1003");
    /// Dedent does not match any open indentation level.
    pub const INCONSISTENT_DEDENT: Self = Self::new("E1004");
    /// String literal is not closed before the end of the line or file.
    pub const UNTERMINATED_STRING: Self = Self::new("E1005");
    /// Unsupported escape sequence in a string literal.
    pub const INVALID_ESCAPE: Self = Self::new("E1006");
    /// Malformed numeric literal (digit-led identifier, overflow, bad float).
    pub const INVALID_NUMBER: Self = Self::new("E1007");
    /// Delimiter is unclosed, unmatched or mismatched.
    pub const DELIMITER_ERROR: Self = Self::new("E1008");

    /// Generic unexpected-token / syntax error.
    pub const SYNTAX_ERROR: Self = Self::new("E1101");
    /// Expected an indented block after a block-introducing colon.
    pub const EXPECTED_BLOCK: Self = Self::new("E1102");
    /// Chained comparisons are rejected in the foundation grammar.
    pub const CHAINED_COMPARISON: Self = Self::new("E1103");
    /// Expected an expression or operand.
    pub const EXPECTED_EXPRESSION: Self = Self::new("E1104");
    /// Assignment is a statement, not an expression.
    pub const ASSIGNMENT_EXPRESSION: Self = Self::new("E1105");
    /// Contract clause is misplaced or out of order (requires/ensures prefix rules).
    pub const CONTRACT_CLAUSE_PLACEMENT: Self = Self::new("E1106");
    /// Reserved contract keyword (`old`/`invariant`) used before its phase.
    pub const RESERVED_CONTRACT_KEYWORD: Self = Self::new("E1107");
    /// Expression or block nesting exceeds the Phase 1 parser depth limit.
    pub const NESTING_TOO_DEEP: Self = Self::new("E1108");

    /// Reference to a name with no visible declaration.
    pub const UNDEFINED_NAME: Self = Self::new("E2002");
    /// Use of a value after it was moved (Phase 2).
    pub const USE_AFTER_MOVE: Self = Self::new("E2001");
    /// Duplicate declaration in the same scope or duplicate function/test name.
    pub const DUPLICATE_NAME: Self = Self::new("E2003");
    /// Assignment to an immutable binding.
    pub const IMMUTABLE_ASSIGNMENT: Self = Self::new("E2004");
    /// Expression or initializer type does not match the expected type.
    pub const TYPE_MISMATCH: Self = Self::new("E2005");
    /// Type name is unknown or invalid in this position.
    pub const UNKNOWN_TYPE: Self = Self::new("E2006");
    /// Operator, member, index or other operation is invalid for the type.
    pub const INVALID_OPERATION: Self = Self::new("E2007");
    /// Integer literal does not fit the target integer type.
    pub const LITERAL_OUT_OF_RANGE: Self = Self::new("E2008");
    /// Non-void function does not return a value on every path.
    pub const MISSING_RETURN: Self = Self::new("E2009");
    /// Call target is not callable or arguments do not match its signature.
    pub const INVALID_CALL: Self = Self::new("E2010");
    /// Invalid entry point or misplaced control-flow statement.
    pub const INVALID_CONTROL_FLOW: Self = Self::new("E2011");
    /// Contract expression does not have type `bool`.
    pub const CONTRACT_NOT_BOOL: Self = Self::new("E2012");
    /// Contract expression is not pure (calls are rejected in Phase 1 contracts).
    pub const CONTRACT_NOT_PURE: Self = Self::new("E2013");
    /// `result` used outside `ensures` of a non-void function.
    pub const RESULT_OUT_OF_SCOPE: Self = Self::new("E2014");
    /// Read of an uninitialized local, field, or element.
    pub const UNINITIALIZED_USE: Self = Self::new("E2015");
    /// Implicit copy of a non-Copy value where an owned transfer is required.
    pub const IMPLICIT_COPY: Self = Self::new("E2016");
    /// Invalid struct declaration, construction, field access, or layout.
    pub const STRUCT_ERROR: Self = Self::new("E2017");
    /// Direct mutation of an invariant-bearing field outside its methods.
    pub const INVARIANT_MUTATION: Self = Self::new("E2018");
    /// Invalid `old(...)` capture placement or expression.
    pub const INVALID_OLD_CAPTURE: Self = Self::new("E2019");
    /// Invalid structure or loop invariant placement, type, or purity.
    pub const INVALID_INVARIANT: Self = Self::new("E2020");
    /// Overlapping mutable and read access to the same root binding
    /// (INV-BORROW-2 whole-root borrow conflict).
    pub const CONFLICTING_BORROW: Self = Self::new("E2021");
    /// Invalid enum declaration, discriminant, variant or layout.
    pub const ENUM_ERROR: Self = Self::new("E2022");
    /// A struct or enum declaration redefines a built-in type name
    /// (any `Primitive::from_name` spelling, ADR-014).
    pub const BUILTIN_TYPE_REDEFINED: Self = Self::new("E2023");
    /// A user declaration hides a built-in function name (ADR-014).
    /// This is a warning, not an error: the declaration keeps its
    /// user meaning and compilation succeeds.
    pub const SHADOWED_BUILTIN: Self = Self::new("W2001");
    /// A module import cannot be resolved from the bundled catalog, or a
    /// qualified name is not a public export of its module (ADR-015).
    pub const UNKNOWN_MODULE: Self = Self::new("E2024");
    /// A `Result[T, E]` value is lost without being handled, returned,
    /// transferred or explicitly discarded (ADR-019, P3.30).
    pub const UNHANDLED_RESULT: Self = Self::new("E2025");
    /// An invalid resource declaration or use (ADR-021, P3.11):
    /// missing or malformed destruction hook, unsupported nested
    /// storage, an explicit hook call, builtin cloning, an
    /// uninitialized resource binding, or whole-owner replacement
    /// through a mutable borrow.
    pub const INVALID_RESOURCE: Self = Self::new("E2026");
    /// An outcome selector on an `ensures` clause (`Result.Ok:` /
    /// `Result.Err:`) names an unknown tag, or the enclosing function
    /// does not return a compiler-known `Result[T, E]` (ADR-025, P3.32).
    pub const INVALID_RESULT_SELECTOR: Self = Self::new("E2027");
    /// Invalid trait declaration (ADR-032).
    pub const INVALID_TRAIT: Self = Self::new("E2028");
    /// Invalid trait implementation (ADR-032).
    pub const INVALID_TRAIT_IMPL: Self = Self::new("E2029");
    /// Trait bound not satisfied (ADR-032).
    pub const TRAIT_BOUND_NOT_SATISFIED: Self = Self::new("E2030");
    /// Ambiguous method call (ADR-032).
    pub const AMBIGUOUS_METHOD: Self = Self::new("E2031");
    /// Invalid or unsupported generic use (ADR-032).
    pub const INVALID_GENERIC: Self = Self::new("E2032");

    /// Internal compiler error: malformed MIR rejected by the verifier.
    pub const INVALID_MIR: Self = Self::new("E9000");
    /// Internal compiler error: inconsistent compiler state.
    pub const INTERNAL_ERROR: Self = Self::new("E9001");
    /// Internal compiler error: object emission or linking failed.
    pub const CODEGEN_ERROR: Self = Self::new("E9002");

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

    /// Whether this code is in the internal compiler error range (`E9xxx`).
    pub fn is_internal(self) -> bool {
        self.0.starts_with("E9")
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

    const PHASE_1_CATALOG: [DiagnosticCode; 50] = [
        DiagnosticCode::MISSING_ENTRY_POINT,
        DiagnosticCode::OUTPUT_ALIASES_SOURCE,
        DiagnosticCode::PROJECT_CREATION_FAILED,
        DiagnosticCode::HOST_LINKER_UNAVAILABLE,
        DiagnosticCode::USE_AFTER_MOVE,
        DiagnosticCode::INVALID_CHARACTER,
        DiagnosticCode::TAB_CHARACTER,
        DiagnosticCode::INVALID_INDENTATION,
        DiagnosticCode::INCONSISTENT_DEDENT,
        DiagnosticCode::UNTERMINATED_STRING,
        DiagnosticCode::INVALID_ESCAPE,
        DiagnosticCode::INVALID_NUMBER,
        DiagnosticCode::DELIMITER_ERROR,
        DiagnosticCode::SYNTAX_ERROR,
        DiagnosticCode::EXPECTED_BLOCK,
        DiagnosticCode::CHAINED_COMPARISON,
        DiagnosticCode::EXPECTED_EXPRESSION,
        DiagnosticCode::ASSIGNMENT_EXPRESSION,
        DiagnosticCode::CONTRACT_CLAUSE_PLACEMENT,
        DiagnosticCode::RESERVED_CONTRACT_KEYWORD,
        DiagnosticCode::NESTING_TOO_DEEP,
        DiagnosticCode::UNDEFINED_NAME,
        DiagnosticCode::DUPLICATE_NAME,
        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
        DiagnosticCode::TYPE_MISMATCH,
        DiagnosticCode::UNKNOWN_TYPE,
        DiagnosticCode::INVALID_OPERATION,
        DiagnosticCode::LITERAL_OUT_OF_RANGE,
        DiagnosticCode::MISSING_RETURN,
        DiagnosticCode::INVALID_CALL,
        DiagnosticCode::INVALID_CONTROL_FLOW,
        DiagnosticCode::CONTRACT_NOT_BOOL,
        DiagnosticCode::CONTRACT_NOT_PURE,
        DiagnosticCode::RESULT_OUT_OF_SCOPE,
        DiagnosticCode::UNINITIALIZED_USE,
        DiagnosticCode::IMPLICIT_COPY,
        DiagnosticCode::STRUCT_ERROR,
        DiagnosticCode::INVARIANT_MUTATION,
        DiagnosticCode::INVALID_OLD_CAPTURE,
        DiagnosticCode::INVALID_INVARIANT,
        DiagnosticCode::CONFLICTING_BORROW,
        DiagnosticCode::ENUM_ERROR,
        DiagnosticCode::BUILTIN_TYPE_REDEFINED,
        DiagnosticCode::SHADOWED_BUILTIN,
        DiagnosticCode::UNKNOWN_MODULE,
        DiagnosticCode::UNHANDLED_RESULT,
        DiagnosticCode::INVALID_RESOURCE,
        DiagnosticCode::INVALID_RESULT_SELECTOR,
        DiagnosticCode::INVALID_GENERIC,
        DiagnosticCode::INVALID_MIR,
    ];

    #[test]
    fn phase_1_codes_follow_the_code_format_and_are_unique() {
        let mut all: Vec<&str> = PHASE_0_CATALOG.iter().map(|code| code.as_str()).collect();
        all.extend(PHASE_1_CATALOG.iter().map(|code| code.as_str()));
        all.extend([
            DiagnosticCode::INTERNAL_ERROR.as_str(),
            DiagnosticCode::CODEGEN_ERROR.as_str(),
        ]);
        for text in &all {
            assert_eq!(text.len(), 5, "code {text:?} must be five characters");
            assert!(
                text.starts_with('E') || text.starts_with('W'),
                "code {text:?} must start with E (error) or W (warning)"
            );
            assert!(
                text[1..].bytes().all(|byte| byte.is_ascii_digit()),
                "code {text:?} must end with four digits"
            );
        }
        let unique: HashSet<&str> = all.iter().copied().collect();
        assert_eq!(unique.len(), all.len());
        assert!(
            unique.contains("E2001"),
            "E2001 allocated for use-after-move"
        );
        assert!(
            unique.contains("E2023"),
            "E2023 allocated for built-in type redefinition"
        );
        assert!(
            unique.contains("W2001"),
            "W2001 allocated for shadowed built-in"
        );
        assert!(
            unique.contains("E2024"),
            "E2024 allocated for unknown module or export"
        );
        assert!(
            unique.contains("E2025"),
            "E2025 allocated for unhandled Result"
        );
        assert!(
            unique.contains("E2026"),
            "E2026 allocated for invalid resource declarations and uses"
        );
        assert!(
            unique.contains("E2027"),
            "E2027 allocated for invalid Result outcome selectors"
        );
        assert!(
            unique.contains("E0106"),
            "E0106 allocated for unavailable host linkers"
        );
    }

    #[test]
    fn only_e9_codes_are_internal() {
        assert!(!DiagnosticCode::HOST_LINKER_UNAVAILABLE.is_internal());
        assert!(!DiagnosticCode::PROJECT_CREATION_FAILED.is_internal());
        assert!(DiagnosticCode::INVALID_MIR.is_internal());
        assert!(DiagnosticCode::INTERNAL_ERROR.is_internal());
        assert!(DiagnosticCode::CODEGEN_ERROR.is_internal());
    }

    #[test]
    fn documented_example_code_round_trips() {
        let code = DiagnosticCode::new("E2001");
        assert_eq!(code.as_str(), "E2001");
        assert_eq!(code.to_string(), "E2001");
        assert_eq!(DiagnosticCode::UNIMPLEMENTED_COMMAND.to_string(), "E0001");
    }
}
