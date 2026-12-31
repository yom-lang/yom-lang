//! Compiler driver for Yom.
//!
//! `yom-driver` owns pipeline orchestration, MIR verification gating, codegen
//! invocation for `yom-codegen`, object/linker execution with the embedded
//! minimal runtime archive and built-in test subprocess orchestration. It
//! returns structured outcomes and `Diagnostic` values; argument parsing,
//! output stream selection and human/JSON rendering belong to `yom-cli`.
//!
//! Target selection lives in [`target`]: the pipeline still builds for the
//! default Linux x86-64 target, while the linker, test runner and CLI derive
//! emission, runtime-compatibility and naming decisions from the shared
//! descriptors in `yom-codegen`.

pub mod editor;
pub mod formatter;
mod linker;
pub(crate) mod modules;
#[cfg(any(windows, test))]
mod msvc;
pub(crate) mod native;
mod pipeline;
mod program;
mod project;
pub mod target;
mod test_runner;

pub use pipeline::{
    BuildOutcome, CheckOutcome, TestCaseResult, TestReport, TestRunOutcome, build_file, check_file,
    test_file,
};
pub use target::{
    DEFAULT_TARGET, default_output_path, default_output_path_for_target, parse_target,
};
