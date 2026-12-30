//! Isolated subprocess execution for the built-in test runner.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_codegen::EntryPoint;
use yom_diagnostics::Diagnostic;
use yom_mir::VerifiedMir;
use yom_source::SourceMap;

use crate::linker::link_entry_for_target_with_native;
use crate::pipeline::{TestCaseResult, TestReport, internal_diagnostic};
use crate::target::DEFAULT_TARGET;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestTempDir {
    path: PathBuf,
}

impl TestTempDir {
    fn new() -> Result<Self, Box<Diagnostic>> {
        let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("yom-tests-{}-{counter}", std::process::id()));
        fs::create_dir_all(&path).map_err(|error| {
            Box::new(internal_diagnostic(format!(
                "cannot create test temporary directory `{}`: {error}",
                path.display()
            )))
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn run_tests(
    sources: &SourceMap,
    verified: &VerifiedMir,
    protected_paths: &[PathBuf],
    native_inputs: &[crate::native::NativeLinkInput],
    filter: Option<&str>,
) -> Result<TestReport, Box<Diagnostic>> {
    let temp_dir = TestTempDir::new()?;
    let mut tests = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;

    let module = verified.module();
    for (index, test) in module.tests.iter().enumerate() {
        if let Some(filter) = filter
            && !test.name.contains(filter)
        {
            continue;
        }
        let executable = temp_dir.path().join(format!(
            "test-{index}{}",
            DEFAULT_TARGET.executable_suffix()
        ));
        // ADR-034: every test executable links the same validated
        // native inputs; they are never silently omitted.
        link_entry_for_target_with_native(
            sources,
            verified,
            EntryPoint::Test(index),
            &executable,
            DEFAULT_TARGET,
            protected_paths,
            native_inputs,
        )?;
        // Automated tests stay noninteractive (ADR-020): test
        // children get a null stdin (clean EOF, so `read_line`
        // reports `EndOfInput`) regardless of the caller's terminal.
        let output = Command::new(&executable)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                internal_diagnostic(format!("failed to run test `{}`: {error}", test.name))
            })?;
        let test_passed = output.status.success();
        let message = if test_passed {
            None
        } else {
            Some(describe_failure(
                &output.status,
                &output.stderr,
                &output.stdout,
            ))
        };
        if test_passed {
            passed += 1;
        } else {
            failed += 1;
        }
        tests.push(TestCaseResult {
            name: test.name.clone(),
            index,
            passed: test_passed,
            message,
        });
    }

    Ok(TestReport {
        tests,
        passed,
        failed,
    })
}

/// The stdout detail prefix printed by a failing bundled
/// `std.testing` assertion before its trap (ADR-027, P3.40). The
/// native runtime and the interpreter emit the identical line; the
/// runner recognizes the prefix here so the report message can
/// carry the actual/expected values next to the fatal location line.
const TESTING_ASSERTION_DETAIL_PREFIX: &str = "testing assertion failed: ";

fn describe_failure(status: &std::process::ExitStatus, stderr: &[u8], stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let fatal = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned);
    // A bundled assertion failure prints its detail to stdout before
    // trapping (both backends); surface the values in the one-line
    // report message instead of discarding the child's stdout.
    let stdout_text = String::from_utf8_lossy(stdout);
    let detail = stdout_text
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix(TESTING_ASSERTION_DETAIL_PREFIX))
        .map(str::to_owned);
    match (fatal, detail) {
        (Some(line), Some(detail)) => format!("{line}: {detail}"),
        (Some(line), None) => line,
        (None, Some(detail)) => format!("{TESTING_ASSERTION_DETAIL_PREFIX}{detail}"),
        (None, None) => match status.code() {
            Some(code) => format!("test exited with status {code}"),
            // Unix signal termination has no exit code; Windows processes
            // report an exit code instead, so keep the wording neutral.
            None => "test terminated abnormally (no exit code)".to_owned(),
        },
    }
}
