//! Lexical analysis for Yom.
//!
//! Phase 0 establishes this crate as part of the compiler workspace. The core
//! grammar freeze (a Phase 0 gate) and the lexer implementation both belong to
//! the Phase 0 review and Phase 1 respectively, so this crate intentionally
//! defines no token kinds, keywords, escapes or indentation rules yet.
//!
//! In Phase 1 this crate will depend on `yom-source` for byte spans and
//! `yom-diagnostics` for lexical diagnostics. Until then it has no
//! dependencies and is not used by the CLI.
