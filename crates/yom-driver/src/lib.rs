//! Compiler driver for Yom.
//!
//! `yom-driver` owns pipeline orchestration, MIR verification gating, codegen
//! invocation for `yom-codegen`, object/linker execution with the embedded
//! minimal runtime archive and built-in test subprocess orchestration. It
//! returns structured outcomes and `Diagnostic` values; argument parsing,
//! output stream selection and human/JSON rendering belong to `yom-cli`.

mod linker;
mod pipeline;
mod test_runner;

pub use pipeline::{
    BuildOutcome, CheckOutcome, TestCaseResult, TestReport, TestRunOutcome, build_file, check_file,
    test_file,
};
