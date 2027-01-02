//! Interactive input and decimal parsing conformance tests
//! (ADR-020, P3.23).
//!
//! The `lines` and `parse` fixture tables each run once as a single
//! scripted input stream through both backends (interpreter with an
//! injected reader, native with piped stdin) and must agree exactly.
//! The two interactive examples run their documented transcripts on
//! both backends. Identity, shadowing, purity, ignored-result and
//! private-operation controls run as small source variants through
//! `analyze_path`; a failing injected reader and a directory native
//! stdin both observe `Io`.

use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{BUNDLED_MODULES, BundledHir, merge_hir_modules, validate_bundled_module};
use crate::pipeline::{analyze_path, build_file};
use yom_hir::{HirEnum, HirEnumField, HirEnumVariant, HirModule, lower_module as lower_hir};
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, VerifiedMir, lower_module as lower_mir,
};
use yom_ownership::validate_result_handling;
use yom_parser::{ParseResult, parse};
use yom_resolve::{SymbolId, SymbolKind, TrustedPrivateOp, resolve_module_with_trusted_ops};
use yom_source::{SourceMap, SourceSpan};
use yom_types::{CanonicalType, Layout, Primitive, Type, check_module};

#[cfg(test)]
mod conversion_matrix;

#[cfg(test)]
mod float_matrix;

#[cfg(test)]
mod observations;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("interactive")
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("interactive")
}

/// Names a built executable for spawning in tests: Windows
/// `CreateProcess` requires an `.exe` extension.
fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-interactive-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.join(name);
        fs::write(&path, source).expect("source writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn analyze_ok(path: &Path) -> (SourceMap, VerifiedMir) {
    let analysis = analyze_path(path);
    assert!(!analysis.internal, "internal: {:?}", analysis.diagnostics);
    assert!(
        analysis.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        analysis.diagnostics
    );
    let verified = analysis.verified.expect("verified MIR");
    (analysis.sources, verified)
}

fn diagnostic_codes(path: &Path) -> Vec<String> {
    analyze_path(path)
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn interpret_bytes(verified: &VerifiedMir, input: &[u8]) -> ExecutionResult {
    let mut cursor = Cursor::new(input.to_vec());
    Interpreter::with_limits(20_000_000, 1024).run_main_with_input(verified, &mut cursor)
}

struct NativeProgram {
    _temp: TempDir,
    exe: PathBuf,
}

fn build_native_program(label: &str, source: &Path) -> NativeProgram {
    let temp = TempDir::new(label);
    let exe = temp.join(&executable_name("program"));
    let outcome = build_file(source, &exe);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    NativeProgram { _temp: temp, exe }
}

impl NativeProgram {
    fn run_with_input(&self, input: &[u8]) -> Output {
        let mut child = Command::new(&self.exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("native program spawns");
        child
            .stdin
            .as_mut()
            .expect("piped stdin")
            .write_all(input)
            .expect("stdin writes");
        child.stdin.take();
        child.wait_with_output().expect("native program runs")
    }
}

fn assert_both_backends(
    label: &str,
    verified: &VerifiedMir,
    native: &NativeProgram,
    input: &[u8],
    expected: &str,
) {
    let interpreted = interpret_bytes(verified, input);
    assert_eq!(
        interpreted.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: interpreter outcome"
    );
    assert_lines(label, "interpreter", &interpreted.stdout, expected);
    let output = native.run_with_input(input);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: native status (stderr: {})",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "",
        "{label}: native stderr"
    );
    assert_lines(
        label,
        "native",
        std::str::from_utf8(&output.stdout).unwrap(),
        expected,
    );
}

fn assert_lines(label: &str, backend: &str, actual: &str, expected: &str) {
    let mut lines = actual.split_inclusive('\n');
    for (index, line) in expected.split_inclusive('\n').enumerate() {
        assert_eq!(
            lines.next(),
            Some(line),
            "{label}: {backend} output index {index}"
        );
    }
    assert_eq!(lines.next(), None, "{label}: {backend} extra output");
}

#[test]
fn library_score_imports_and_propagates_on_both_backends() {
    let path = fixtures_dir().with_file_name("library").join("score.yom");
    let (_, verified) = analyze_ok(&path);
    let native = build_native_program("score", &path);
    for (input, expected) in [
        (" 120 \r\n", "score:100\n"),
        ("-1", "score:0\n"),
        ("42", "score:42\n"),
        ("", "error\n"),
        ("invalid", "error\n"),
        ("9223372036854775808", "error\n"),
    ] {
        assert_both_backends("score", &verified, &native, input.as_bytes(), expected);
    }
    let tests = crate::pipeline::test_file(&path, None);
    assert!(!tests.has_errors(), "{:?}", tests.diagnostics);
    let report = tests.report.expect("score test report");
    assert!(report.all_passed() && report.passed == 1);
}

#[test]
fn library_examples_agree_on_both_backends() {
    let root = fixtures_dir().with_file_name("library");
    for name in [
        "buffers",
        "paths",
        "numeric",
        "numeric_edges",
        "clock",
        "text",
        "data",
    ] {
        let path = root.join(format!("{name}.yom"));
        let expected = fs::read_to_string(path.with_extension("yom.stdout"))
            .expect("library transcript")
            .replace("\r\n", "\n");
        let (_, verified) = analyze_ok(&path);
        let native = build_native_program(name, &path);
        assert_both_backends(name, &verified, &native, b"", &expected);
    }
}

#[test]
fn library_bounds_and_clock_contracts_trap_on_both_backends() {
    use yom_mir::TrapKind;
    for (module, call, kind, message) in [
        (
            "string",
            "string.slice(\"é\", 1, 2)",
            TrapKind::BoundsCheck,
            "index out of bounds",
        ),
        (
            "bytes",
            "buffer_len(bytes.slice(bytes.encode_utf8(\"abc\"), 0, 4))",
            TrapKind::AssertionFailed,
            "assertion failed",
        ),
        (
            "time",
            "time.difference_ns(-9223372036854775807 - 1, 9223372036854775807)",
            TrapKind::Overflow,
            "integer overflow",
        ),
        (
            "string",
            "string.slice(\"é\", 0, 1)",
            TrapKind::BoundsCheck,
            "index out of bounds",
        ),
        (
            "string",
            "string.slice(\"ab\", 0, 3)",
            TrapKind::BoundsCheck,
            "index out of bounds",
        ),
        (
            "time",
            "time.hours(2562048)",
            TrapKind::PreconditionFailed,
            "precondition failed",
        ),
        (
            "time",
            "time.elapsed_ns(9, 8)",
            TrapKind::PreconditionFailed,
            "precondition failed",
        ),
    ] {
        let temp = TempDir::new(module);
        let source = format!("import std.{module}\n\nfn main():\n    print({call})\n");
        let path = temp.write("trap.yom", &source);
        let (_, verified) = analyze_ok(&path);
        let interpreted = interpret_bytes(&verified, b"");
        assert!(
            matches!(interpreted.outcome, ExecutionOutcome::Trapped { kind: k, .. } if k == kind),
            "{call}: {:?}",
            interpreted.outcome
        );
        let output = build_native_program(module, &path).run_with_input(b"");
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{call}: {output:?}"
        );
    }
}

#[test]
fn library_streams_preserve_channels_and_report_write_failure() {
    let path = fixtures_dir().with_file_name("library").join("streams.yom");
    let (_, verified) = analyze_ok(&path);
    let native = build_native_program("streams", &path);
    let interpreted = interpret_bytes(&verified, b"");
    assert_eq!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(interpreted.stdout, "é!\n42\n");
    assert_eq!(
        interpreted.stderr,
        "INFO: start\nWARN: check\nERROR: failed\n"
    );
    let output = native.run_with_input(b"");
    assert!(output.status.success());
    assert_eq!(output.stdout, interpreted.stdout.as_bytes());
    assert_eq!(output.stderr, interpreted.stderr.as_bytes());
    #[cfg(target_os = "linux")]
    for diagnostic in [true, false] {
        let full = fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let mut command = Command::new(&native.exe);
        if diagnostic {
            command.stderr(full);
        } else {
            command.stdout(full);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(9));
    }
}

#[test]
fn library_private_operations_and_bad_arguments_are_rejected() {
    for (module, call, code) in [
        ("bytes", "__decode_utf8(buffer_new())", "E2002"),
        ("bytes", "__encode_utf8(\"x\")", "E2002"),
        ("string", "__slice(\"x\", 0, 1)", "E2002"),
        ("io", "io.write(\"x\")", "E2025"),
        ("log", "log.warn(\"x\")", "E2025"),
        ("log", "__write_stderr(\"x\")", "E2002"),
        ("time", "__monotonic_ns()", "E2002"),
        ("bytes", "bytes.decode_utf8(1)", "E2005"),
        ("sort", "sort.sorted(\"abc\")", "E2005"),
        ("collections", "collections.unique(1)", "E2005"),
        ("path", "path.filename_posix(1)", "E2005"),
        ("csv", "csv.missing()", "E2024"),
        ("json", "json.missing()", "E2024"),
        ("time", "time.missing()", "E2024"),
        ("random", "random.missing()", "E2024"),
        ("decimal", "decimal.missing()", "E2024"),
        ("option", "option.missing()", "E2024"),
        ("result", "result.missing()", "E2024"),
        ("fmt", "fmt.missing()", "E2024"),
    ] {
        let source = format!("import std.{module}\n\nfn main():\n    {call}\n");
        let temp = TempDir::new(module);
        let path = temp.write("bad.yom", &source);
        let exe = temp.join(&executable_name("bad"));
        let outcome = build_file(&path, &exe);
        assert!(!outcome.internal && !exe.exists());
        assert!(
            outcome.diagnostics.iter().any(|d| d.code.as_str() == code),
            "{call}: {:?}",
            outcome.diagnostics
        );
    }
}

#[test]
fn lines_table_matches_both_backends() {
    let path = fixtures_dir().join("lines.yom");
    let (_sources, verified) = analyze_ok(&path);
    let native = build_native_program("lines", &path);

    let mut input: Vec<u8> = Vec::new();
    let mut expected = String::new();
    let short_line = |input: &mut Vec<u8>, expected: &mut String, line: &[u8], text: &str| {
        input.extend_from_slice(line);
        input.push(b'\n');
        expected.push_str(&format!("Ok:{}\n", line.len()));
        expected.push_str(text);
        expected.push('\n');
    };
    short_line(&mut input, &mut expected, b"hello", "hello");
    short_line(&mut input, &mut expected, b"", "");
    short_line(&mut input, &mut expected, b"  spaced  ", "  spaced  ");
    short_line(&mut input, &mut expected, "é".as_bytes(), "é");
    // CRLF: the CR is stripped with the LF.
    input.extend_from_slice(b"cr\r\n");
    expected.push_str("Ok:2\ncr\n");
    // A lone CR survives.
    input.extend_from_slice(b"lone\rcr\n");
    expected.push_str("Ok:7\nlone\rcr\n");
    // Embedded NUL is ordinary text. Surrogates and overlong encodings
    // remain InvalidText and do not consume the next line.
    short_line(&mut input, &mut expected, b"bad\0nul", "bad\0nul");
    input.extend_from_slice(&[0xff, 0xfe, b'\n']);
    expected.push_str("Err:InvalidText\n");
    input.extend_from_slice(&[0xed, 0xa0, 0x80, b'\n']);
    expected.push_str("Err:InvalidText\n");
    input.extend_from_slice(&[0xc0, 0xaf, b'\n']);
    expected.push_str("Err:InvalidText\n");
    short_line(&mut input, &mut expected, b"recovered", "recovered");
    // Exactly 65,536 payload bytes fit, with LF and with CRLF.
    input.extend_from_slice(&vec![b'a'; 65_536]);
    input.push(b'\n');
    expected.push_str("Ok:65536\n");
    input.extend_from_slice(&vec![b'b'; 65_536]);
    input.extend_from_slice(b"\r\n");
    expected.push_str("Ok:65536\n");
    // One past the limit is LineTooLong; the rest of the rejected
    // line drains so the following line reads cleanly.
    input.extend_from_slice(&vec![b'c'; 65_537]);
    input.push(b'\n');
    expected.push_str("Err:LineTooLong\n");
    input.extend_from_slice(&vec![b'f'; 65_537]);
    input.extend_from_slice(b"\r\n");
    expected.push_str("Err:LineTooLong\n");
    input.extend_from_slice(&vec![b'g'; 70_000]);
    input.push(b'\n');
    expected.push_str("Err:LineTooLong\n");
    short_line(&mut input, &mut expected, b"after-long", "after-long");
    // Clean EOF after bytes: the unterminated final line returns
    // once, then the next read is EndOfInput.
    input.extend_from_slice(b"final-no-newline");
    expected.push_str("Ok:16\nfinal-no-newline\nErr:EndOfInput\n");

    assert_both_backends("lines-table", &verified, &native, &input, &expected);

    // Empty stream: immediate EndOfInput, distinguished from an
    // empty Ok line above.
    assert_both_backends("lines-eof", &verified, &native, b"", "Err:EndOfInput\n");
    // 65,536 bytes plus CR at clean EOF (no stripping) is too long,
    // then EOF.
    let mut eof_cr = vec![b'd'; 65_536];
    eof_cr.push(b'\r');
    assert_both_backends(
        "lines-eof-cr",
        &verified,
        &native,
        &eof_cr,
        "Err:LineTooLong\nErr:EndOfInput\n",
    );
    // A lone trailing CR on an unterminated final line is preserved.
    assert_both_backends(
        "lines-lone-cr-eof",
        &verified,
        &native,
        b"abc\r",
        "Ok:4\nabc\r\nErr:EndOfInput\n",
    );
}

#[test]
fn parse_table_matches_both_backends() {
    let path = fixtures_dir().join("parse.yom");
    let (_sources, verified) = analyze_ok(&path);
    let native = build_native_program("parse", &path);

    let cases: &[(&[u8], &str)] = &[
        (b"0\n", "Ok:0\n"),
        (b"+000\n", "Ok:0\n"),
        (b"-0\n", "Ok:0\n"),
        (b"42\r\n", "Ok:42\n"),
        (b"-42\n", "Ok:-42\n"),
        (b"9223372036854775807\n", "Ok:9223372036854775807\n"),
        (b"+9223372036854775807\n", "Ok:9223372036854775807\n"),
        (b"-9223372036854775808\n", "Ok:-9223372036854775808\n"),
        (b"9223372036854775808\n", "Overflow\n"),
        (b"-9223372036854775809\n", "Overflow\n"),
        (b"\n", "InvalidInteger\n"),
        (b"+\n", "InvalidInteger\n"),
        (b"-\n", "InvalidInteger\n"),
        (b" 42\n", "InvalidInteger\n"),
        (b"42 \n", "InvalidInteger\n"),
        (b"4_2\n", "InvalidInteger\n"),
        (b"0x10\n", "InvalidInteger\n"),
        (b"42x\n", "InvalidInteger\n"),
        (b"7\r7\n", "InvalidInteger\n"),
        ("４２\n".as_bytes(), "InvalidInteger\n"),
        (b"999999999999999999999999999x\n", "InvalidInteger\n"),
        (b"-9223372036854775808 \n", "InvalidInteger\n"),
    ];
    let mut input: Vec<u8> = Vec::new();
    let mut expected = String::new();
    for (line, outcome) in cases {
        input.extend_from_slice(line);
        expected.push_str(outcome);
    }
    // Invalid syntax wins over overflow even after a very long digit
    // prefix; a merely long valid decimal is Overflow, and a long
    // run of leading zeros is a small Ok (no digit-count limit).
    input.extend_from_slice(format!("{}x\n", "9".repeat(10_000)).as_bytes());
    expected.push_str("InvalidInteger\n");
    input.extend_from_slice(format!("{}\n", "9".repeat(10_000)).as_bytes());
    expected.push_str("Overflow\n");
    input.extend_from_slice(format!("{}42\n", "0".repeat(5_000)).as_bytes());
    expected.push_str("Ok:42\n");
    expected.push_str("Read:EndOfInput\n");

    assert_both_backends("parse-table", &verified, &native, &input, &expected);
}

#[test]
fn calculator_example_transcripts_match_both_backends() {
    let path = examples_dir().join("calculator.yom");
    let (_sources, verified) = analyze_ok(&path);
    let native = build_native_program("calculator", &path);
    let cases: &[(&[u8], &str)] = &[
        (b"12\n3\n", "Dividend:\nDivisor:\n4\n"),
        (b"12\n0\n", "Dividend:\nDivisor:\ndivision by zero\n"),
        (
            b"-9223372036854775808\n-1\n",
            "Dividend:\nDivisor:\ninteger overflow\n",
        ),
        (b"x\n", "Dividend:\ninvalid integer\n"),
        (b"12\n", "Dividend:\nDivisor:\nend of input\n"),
        (b"", "Dividend:\nend of input\n"),
        (b"9999999999999999999\n", "Dividend:\ninteger overflow\n"),
        (b"-12\n3\n", "Dividend:\nDivisor:\n-4\n"),
    ];
    for (index, (input, expected)) in cases.iter().enumerate() {
        assert_both_backends(
            &format!("calculator-{index}"),
            &verified,
            &native,
            input,
            expected,
        );
    }
}

#[test]
fn student_grades_example_transcripts_match_both_backends() {
    let path = examples_dir().join("student_grades.yom");
    let (_sources, verified) = analyze_ok(&path);
    let native = build_native_program("student", &path);
    let cases: &[(&[u8], &str)] = &[
        (b"+90\r\n", "Score:\nA\n"),
        (b"101\n", "Score:\nout of range\n"),
        (b"-1\n", "Score:\nout of range\n"),
        (b"\n", "Score:\ninvalid integer\n"),
        (b"", "Score:\nend of input\n"),
        (b"80\n", "Score:\nB\n"),
        (b"59\n", "Score:\nF\n"),
        (b"9223372036854775808\n", "Score:\ninteger overflow\n"),
    ];
    for (index, (input, expected)) in cases.iter().enumerate() {
        assert_both_backends(
            &format!("student-{index}"),
            &verified,
            &native,
            input,
            expected,
        );
    }
}

#[test]
fn combined_fixture_identity_reuse_and_cleanup_match_both_backends() {
    let path = fixtures_dir().join("combined.yom");
    let (_sources, verified) = analyze_ok(&path);
    let native = build_native_program("combined", &path);
    assert_both_backends(
        "combined-ok",
        &verified,
        &native,
        b"42\n-7\n",
        concat!(
            "Io\nIo\nInvalidText\nOverflow\n",
            "parsed:42\nreuse:42\ndelta:0\nscore:-7\n",
        ),
    );
    assert_both_backends(
        "combined-err",
        &verified,
        &native,
        b"x\n",
        concat!(
            "Io\nIo\nInvalidText\nOverflow\n",
            "InvalidInteger\nreuse:x\ndelta:0\nscore-err:EndOfInput\n",
        ),
    );
}

struct FailAfterPartial {
    pos: usize,
}

impl Read for FailAfterPartial {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        const BYTES: &[u8] = b"ab";
        if self.pos < BYTES.len() && !buffer.is_empty() {
            buffer[0] = BYTES[self.pos];
            self.pos += 1;
            Ok(1)
        } else {
            Err(std::io::Error::other("injected failure"))
        }
    }
}

#[test]
fn injected_reader_failures_are_io_not_eof() {
    let path = fixtures_dir().join("lines.yom");
    let (_sources, verified) = analyze_ok(&path);
    // Failure after partial data: no partial line is returned.
    let mut partial = FailAfterPartial { pos: 0 };
    let result =
        Interpreter::with_limits(20_000_000, 1024).run_main_with_input(&verified, &mut partial);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "Err:Io\n");
    // Immediate failure is also Io, distinct from clean EOF.
    let mut immediate = FailAfterPartial { pos: 2 };
    let result =
        Interpreter::with_limits(20_000_000, 1024).run_main_with_input(&verified, &mut immediate);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "Err:Io\n");
}

#[cfg(unix)]
#[test]
fn native_directory_stdin_is_io() {
    let path = fixtures_dir().join("lines.yom");
    let native = build_native_program("lines-dir", &path);
    let temp = TempDir::new("dir-stdin");
    let directory = fs::File::open(&temp.path).expect("directory opens");
    let output = Command::new(&native.exe)
        .stdin(directory)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("native program runs");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Err:Io\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[cfg(windows)]
#[test]
fn native_write_only_stdin_is_io() {
    // The Windows failed-stdin control (ADR-020/ADR-026): a directory
    // cannot be opened as a file handle this way on Windows, so the
    // child inherits a write-only file as stdin instead. Reading it
    // fails in the CRT, which must surface as `Io` — never a partial
    // line, clean EOF, or a substituted interpreter result.
    let path = fixtures_dir().join("lines.yom");
    let native = build_native_program("lines-write-only", &path);
    let temp = TempDir::new("write-only-stdin");
    let write_only = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(temp.join("stdin.txt"))
        .expect("write-only stdin file opens");
    let output = Command::new(&native.exe)
        .stdin(write_only)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("native program runs");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Err:Io\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

fn variant_codes(label: &str, source: &str) -> Vec<String> {
    let temp = TempDir::new(label);
    let path = temp.write("variant.yom", source);
    diagnostic_codes(&path)
}

fn variant_runs(label: &str, source: &str, input: &[u8]) -> ExecutionResult {
    let temp = TempDir::new(label);
    let path = temp.write("variant.yom", source);
    let (_sources, verified) = analyze_ok(&path);
    interpret_bytes(&verified, input)
}

#[test]
fn ignored_results_are_e2025_and_discard_result_is_the_opt_out() {
    let codes = variant_codes(
        "bare-read",
        "import std.io\n\nfn main():\n    io.read_line()\n",
    );
    assert_eq!(codes, ["E2025"], "{codes:?}");
    let codes = variant_codes(
        "lost-parse",
        concat!(
            "import std.convert\n\nfn main():\n",
            "    let value = convert.parse_int(\"1\")\n    print(1)\n",
        ),
    );
    assert_eq!(codes, ["E2025"], "{codes:?}");
    // Losing the last Copy alias of a parse outcome is the same loss.
    let codes = variant_codes(
        "lost-copy-alias",
        concat!(
            "import std.convert\n\nfn main():\n",
            "    let value = convert.parse_int(\"1\")\n",
            "    let alias = value\n    print(1)\n",
        ),
    );
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2025"),
        "{codes:?}"
    );
    let result = variant_runs(
        "discard-ok",
        concat!(
            "import std.io\n\nfn main():\n",
            "    discard_result(io.read_line())\n    print(1)\n",
        ),
        b"",
    );
    assert_eq!(result.stdout, "1\n");
}

#[test]
fn interactive_calls_are_impure_in_predicates_and_old() {
    let codes = variant_codes(
        "requires-call",
        concat!(
            "import std.convert\n\n",
            "fn f(text: string) -> bool:\n",
            "    requires convert.parse_int(text) == convert.parse_int(text)\n",
            "    return true\n\n",
            "fn main():\n    print(f(\"1\"))\n",
        ),
    );
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2013"),
        "{codes:?}"
    );
    let codes = variant_codes(
        "invariant-call",
        concat!(
            "import std.convert\n\n",
            "struct S:\n    text: string\n",
            "    invariant convert.parse_int(self.text) == convert.parse_int(self.text)\n\n",
            "fn main():\n    print(1)\n",
        ),
    );
    assert!(
        !codes.is_empty() && codes.iter().all(|code| code == "E2020"),
        "{codes:?}"
    );
    let codes = variant_codes(
        "old-call",
        concat!(
            "import std.convert\n\n",
            "fn f(text: string) -> int:\n",
            "    ensures result >= old(convert.parse_int(text))\n",
            "    return 0\n\n",
            "fn main():\n    print(f(\"1\"))\n",
        ),
    );
    assert!(codes.iter().any(|code| code == "E2019"), "{codes:?}");
}

#[test]
fn input_error_shadowing_and_reservation_controls() {
    // A module function named `InputError` keeps its ordinary meaning.
    let result = variant_runs(
        "fn-shadow",
        "fn InputError() -> int:\n    return 7\n\nfn main():\n    print(InputError())\n",
        b"",
    );
    assert_eq!(result.stdout, "7\n");
    // A local named `InputError` is an ordinary value receiver.
    let result = variant_runs(
        "local-shadow",
        concat!(
            "struct Holder:\n    Io: int\n\n",
            "fn main():\n",
            "    let InputError = Holder { Io: 3 }\n    print(InputError.Io)\n",
        ),
        b"",
    );
    assert_eq!(result.stdout, "3\n");
    // In pattern position the same local shadow wins over the
    // fallback enum, so the arms are not InputError variants.
    let codes = variant_codes(
        "pattern-shadow",
        concat!(
            "fn f(take error: InputError) -> int:\n",
            "    let InputError = 1\n",
            "    match error:\n",
            "        case InputError.EndOfInput:\n            return 0\n",
            "        case InputError.Io:\n            return 1\n",
            "        case InputError.InvalidText:\n            return 2\n",
            "        case InputError.LineTooLong:\n            return 3\n",
            "        case InputError.InvalidInteger:\n            return 4\n",
            "        case InputError.Overflow:\n            return 5\n\n",
            "fn main():\n    print(f(InputError.Io))\n",
        ),
    );
    assert!(codes.iter().any(|code| code == "E2022"), "{codes:?}");
    // A module function of the same name shadows the pattern
    // qualifier the same way.
    let codes = variant_codes(
        "pattern-fn-shadow",
        concat!(
            "fn InputError() -> int:\n    return 1\n\n",
            "fn f(take error: InputError) -> int:\n",
            "    match error:\n",
            "        case InputError.EndOfInput:\n            return 0\n",
            "        case InputError.Io:\n            return 1\n",
            "        case InputError.InvalidText:\n            return 2\n",
            "        case InputError.LineTooLong:\n            return 3\n",
            "        case InputError.InvalidInteger:\n            return 4\n",
            "        case InputError.Overflow:\n            return 5\n\n",
            "fn main():\n    print(f(InputError.Io))\n",
        ),
    );
    assert!(codes.iter().any(|code| code == "E2022"), "{codes:?}");
    // Type declarations named InputError are reserved (E2023).
    for (label, decl) in [
        ("struct-reserved", "struct InputError:\n    io: int\n"),
        ("enum-reserved", "enum InputError:\n    Io\n    Other\n"),
    ] {
        let codes = variant_codes(label, &format!("{decl}\nfn main():\n    print(1)\n"));
        assert!(
            codes.iter().any(|code| code == "E2023"),
            "{label}: {codes:?}"
        );
    }
}

#[test]
fn input_error_without_imports_and_wrong_uses() {
    // Available in type position everywhere, even without imports.
    let result = variant_runs(
        "no-imports",
        concat!(
            "fn main():\n",
            "    let error: InputError = InputError.LineTooLong\n",
            "    match error:\n",
            "        case InputError.EndOfInput:\n            print(\"EndOfInput\")\n",
            "        case InputError.Io:\n            print(\"Io\")\n",
            "        case InputError.InvalidText:\n            print(\"InvalidText\")\n",
            "        case InputError.LineTooLong:\n            print(\"LineTooLong\")\n",
            "        case InputError.InvalidInteger:\n            print(\"InvalidInteger\")\n",
            "        case InputError.Overflow:\n            print(\"Overflow\")\n",
        ),
        b"",
    );
    assert_eq!(result.stdout, "LineTooLong\n");

    let cases: &[(&str, &str, &str)] = &[
        (
            "unknown-variant",
            "fn main():\n    let e: InputError = InputError.Foo\n    print(1)\n",
            "E2022",
        ),
        (
            "bare-value",
            "fn main():\n    let e = InputError\n    print(1)\n",
            "E2010",
        ),
        (
            "variant-arity",
            "fn main():\n    let e: InputError = InputError.Io(1)\n    print(1)\n",
            "E2010",
        ),
        (
            "parse-arg-type",
            concat!(
                "import std.convert\n\nfn main():\n",
                "    match convert.parse_int(3):\n",
                "        case Result.Ok(n):\n            print(n)\n",
                "        case Result.Err(e):\n            print(0)\n",
            ),
            "E2005",
        ),
        (
            "read-arity",
            concat!(
                "import std.io\n\nfn main():\n",
                "    match io.read_line(1):\n",
                "        case Result.Ok(t):\n            print(t)\n",
                "        case Result.Err(e):\n            print(\"e\")\n",
            ),
            "E2010",
        ),
        (
            "propagate-mismatch",
            concat!(
                "import std.io\n\n",
                "fn f() -> Result[int, string]:\n",
                "    let text = io.read_line()?\n",
                "    return Result.Ok(string_len(text))\n\n",
                "fn main():\n    print(1)\n",
            ),
            "E2005",
        ),
    ];
    for (label, source, expected_code) in cases {
        let codes = variant_codes(label, source);
        assert!(
            codes.iter().any(|code| code == expected_code),
            "{label}: expected {expected_code} in {codes:?}"
        );
    }
}

#[test]
fn private_operations_are_not_user_callable_but_user_functions_work() {
    let codes = variant_codes(
        "readline-undefined",
        "fn main():\n    let value = __read_line()\n    print(1)\n",
    );
    assert_eq!(codes, ["E2002"], "{codes:?}");
    let result = variant_runs(
        "readline-user-fn",
        "fn __read_line() -> int:\n    return 7\n\nfn main():\n    print(__read_line())\n",
        b"",
    );
    assert_eq!(result.stdout, "7\n");
    let result = variant_runs(
        "byteat-user-fn",
        concat!(
            "fn __byte_at(text: string, index: int) -> int:\n    return index + 65\n\n",
            "fn main():\n    print(__byte_at(\"x\", 2))\n",
        ),
        b"",
    );
    assert_eq!(result.stdout, "67\n");
}

#[test]
fn both_import_orders_and_unused_imports_merge() {
    for (label, source) in [
        (
            "io-first",
            concat!(
                "import std.io\nimport std.convert\n\n",
                "fn main():\n",
                "    match io.read_line():\n",
                "        case Result.Ok(text):\n",
                "            match convert.parse_int(text):\n",
                "                case Result.Ok(n):\n                    print(n)\n",
                "                case Result.Err(e):\n                    print(0)\n",
                "        case Result.Err(e):\n            print(0)\n",
            ),
        ),
        (
            "convert-first",
            concat!(
                "import std.convert\nimport std.io\n\n",
                "fn main():\n",
                "    match io.read_line():\n",
                "        case Result.Ok(text):\n",
                "            match convert.parse_int(text):\n",
                "                case Result.Ok(n):\n                    print(n)\n",
                "                case Result.Err(e):\n                    print(0)\n",
                "        case Result.Err(e):\n            print(0)\n",
            ),
        ),
    ] {
        let result = variant_runs(label, source, b"5\n");
        assert_eq!(result.stdout, "5\n", "{label}");
    }

    // An imported-but-unused module is still included with a merge
    // target for its bodies.
    let temp = TempDir::new("unused-import");
    let path = temp.write(
        "unused.yom",
        "import std.io\nimport std.convert\n\nfn main():\n    print(1)\n",
    );
    let (sources, verified) = analyze_ok(&path);
    assert_eq!(sources.len(), 3, "entry plus io plus convert");
    let module = verified.module();
    for expected in ["std.io.read_line", "std.convert.parse_int"] {
        assert!(
            module.functions.iter().any(|f| f.name == expected),
            "{expected} is merged"
        );
    }
    // Exactly one merged InputError and one merged pair of reviewed
    // Result specializations.
    for (name, count) in [
        ("InputError", 1),
        ("Result[string, InputError]", 1),
        ("Result[int, InputError]", 1),
    ] {
        assert_eq!(
            module.enums.iter().filter(|e| e.name == name).count(),
            count,
            "{name}"
        );
    }
    let result = interpret_bytes(&verified, b"");
    assert_eq!(result.stdout, "1\n");
}

fn parse_source(source: &str) -> ParseResult {
    let mut sources = SourceMap::new();
    let id = sources.add_file("test.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    parsed
}

#[test]
fn trusted_capability_binds_only_with_the_capability() {
    for catalog in BUNDLED_MODULES.iter().filter(|m| !m.trusted_ops.is_empty()) {
        let path_last = catalog.display_name;
        let parsed = parse_source(catalog.source);
        let mut sources = SourceMap::new();
        let dependencies =
            super::load_bundled_modules(&mut sources, &parsed, BUNDLED_MODULES).unwrap();
        let inputs = dependencies
            .into_iter()
            .map(|m| {
                let super::LoadedBody::Source(parsed) = m.body else {
                    unreachable!()
                };
                crate::pipeline::QueryModuleInput {
                    source_id: m.source_id,
                    identity: m.identity,
                    path: m.path,
                    bundled: true,
                    trusted_ops: m.trusted_ops,
                    canonical_path: None,
                    text: sources.file(m.source_id).unwrap().text().to_owned(),
                    parsed,
                }
            })
            .collect();
        let bindings: Vec<_> = crate::pipeline::prepare_query_modules(inputs)
            .into_iter()
            .map(|m| yom_resolve::ImportedModule {
                path: m.path,
                exports: m.exports,
            })
            .collect();
        let trusted =
            yom_resolve::resolve_catalog_module(&parsed.module, &bindings, catalog.trusted_ops);
        assert!(
            trusted.diagnostics.is_empty(),
            "{path_last} with capability: {:?}",
            trusted.diagnostics
        );
        for operation in catalog.trusted_ops {
            let name = operation.name();
            assert!(
                trusted
                    .resolution
                    .symbols()
                    .symbols()
                    .iter()
                    .any(|symbol| { symbol.kind == SymbolKind::Builtin && symbol.name == name }),
                "{path_last}: {name} bound as a dedicated builtin"
            );
        }
        let untrusted = yom_resolve::resolve_module_with_imports(&parsed.module, &bindings);
        assert!(
            untrusted
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_str() == "E2002"),
            "{path_last} without capability is undefined: {:?}",
            untrusted.diagnostics
        );
    }
}

#[test]
fn catalog_validation_requires_the_reviewed_signatures() {
    for (path_last, _) in [("io", ()), ("convert", ())] {
        let catalog = BUNDLED_MODULES
            .iter()
            .find(|module| module.path.join(".") == format!("std.{path_last}"))
            .expect("bundled module");
        let parsed = parse_source(catalog.source);
        let diagnostics = validate_bundled_module(&format!("std.{path_last}"), &parsed);
        assert!(diagnostics.is_empty(), "{path_last}: {diagnostics:?}");
    }

    let cases: &[(&str, &str, &str)] = &[
        (
            "std.io",
            "pub fn read_line() -> Result[int, InputError]:\n    return Result.Err(InputError.Io)\n",
            "pub fn read_line() -> Result[string, InputError]",
        ),
        (
            "std.io",
            "fn read_line() -> Result[string, InputError]:\n    return Result.Err(InputError.Io)\n",
            "pub fn read_line() -> Result[string, InputError]",
        ),
        (
            "std.io",
            "fn helper(a: int) -> int:\n    return a\n",
            "pub fn read_line() -> Result[string, InputError]",
        ),
        (
            "std.convert",
            "pub fn parse_int(mut text: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n",
            "pub fn parse_int(text: string) -> Result[int, InputError]",
        ),
        (
            "std.convert",
            "pub fn parse_int(value: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n",
            "pub fn parse_int(text: string) -> Result[int, InputError]",
        ),
    ];
    for (dotted, source, expected_signature) in cases {
        let parsed = parse_source(source);
        let diagnostics = validate_bundled_module(dotted, &parsed);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024"
                    && diagnostic.message.contains("expected")
                    && diagnostic.message.contains(expected_signature)
            }),
            "{dotted} {source:?} -> {diagnostics:?}"
        );
    }

    // Elsewhere in those modules: no Result parameters, no other
    // Result success shapes, even in private helpers.
    let with_valid_convert = |helper: &str| -> String {
        format!(
            "pub fn parse_int(text: string) -> Result[int, InputError]:\n    return Result.Ok(0)\n\n{helper}"
        )
    };
    for (helper, fragment) in [
        (
            "fn h(x: Result[int, InputError]) -> int:\n    return 0\n",
            "take only primitive parameter types",
        ),
        (
            "fn h(text: string) -> Result[string, InputError]:\n    return Result.Err(InputError.Io)\n",
            "return only primitive types",
        ),
        (
            "fn h(x: Option[int]) -> int:\n    return 0\n",
            "take only primitive parameter types",
        ),
    ] {
        let parsed = parse_source(&with_valid_convert(helper));
        let diagnostics = validate_bundled_module("std.convert", &parsed);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code.as_str() == "E2024" && diagnostic.message.contains(fragment)
            }),
            "{helper:?} -> {diagnostics:?}"
        );
    }
}

fn span_text(sources: &SourceMap, span: SourceSpan) -> String {
    sources.file(span.file()).expect("span file").text()[span.start()..span.end()].to_owned()
}

#[test]
fn merged_identity_is_semantic_not_exporter_local() {
    // The entry annotates the reviewed types itself; the merged
    // module must carry exactly one InputError and one of each
    // reviewed Result specialization, with entry and bundled spans
    // keeping their own file identities. (The unused-import test
    // covers the seeded-from-entry half; this covers used calls.)
    let temp = TempDir::new("identity");
    let path = temp.write(
        "identity.yom",
        concat!(
            "import std.io\nimport std.convert\n\nfn main():\n",
            "    let text_result: Result[string, InputError] = io.read_line()\n",
            "    match text_result:\n",
            "        case Result.Ok(text):\n",
            "            let int_result: Result[int, InputError] = convert.parse_int(text)\n",
            "            match int_result:\n",
            "                case Result.Ok(n):\n                    print(n)\n",
            "                case Result.Err(e):\n                    print(0)\n",
            "        case Result.Err(e):\n            print(0)\n",
        ),
    );
    let (sources, verified) = analyze_ok(&path);
    let module = verified.module();
    let mut symbols: Vec<_> = module
        .functions
        .iter()
        .filter_map(|function| function.symbol)
        .collect();
    symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
    let unique: std::collections::HashSet<_> = symbols.iter().copied().collect();
    assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
    for name in [
        "InputError",
        "Result[string, InputError]",
        "Result[int, InputError]",
    ] {
        assert_eq!(
            module.enums.iter().filter(|e| e.name == name).count(),
            1,
            "{name}"
        );
    }
    let bundled_span = module
        .functions
        .iter()
        .find(|function| function.name == "std.io.read_line")
        .expect("bundled read_line")
        .span;
    assert_eq!(
        sources.file(bundled_span.file()).expect("file").name(),
        "std/io.yom"
    );
    assert!(span_text(&sources, bundled_span).contains("read_line"));
    let result = interpret_bytes(&verified, b"42\n");
    assert_eq!(result.stdout, "42\n");
}

#[test]
fn merge_allocates_fresh_ids_for_missing_synthetic_keys() {
    // ADR-020 merge step 3 exercised directly: with no entry seed,
    // the first exporter template for `Result[int, InputError]`
    // allocates a fresh ID beyond every ordinary range (entry range
    // 5 + two bundled ranges of 10, so fresh IDs start at 25), its
    // `InputError` payload has no template in that exporter and is
    // constructed from its canonical key at the next fresh ID, and
    // a second exporter of `InputError` reuses that one definition.
    let parsed = parse_source("fn main():\n    print(1)\n");
    let span = parsed.module.span;
    let unit_variants = |symbol: SymbolId| HirEnum {
        is_specialization: false,
        symbol,
        name: "InputError".to_owned(),
        is_pub: false,
        variants: [
            "EndOfInput",
            "Io",
            "InvalidText",
            "LineTooLong",
            "InvalidInteger",
            "Overflow",
        ]
        .iter()
        .enumerate()
        .map(|(tag, name)| HirEnumVariant {
            name: (*name).to_owned(),
            discriminant: tag as u32,
            payload: Vec::new(),
            span,
        })
        .collect(),
        copyable: true,
        payload_offset: 4,
        layout: Layout { size: 4, align: 4 },
        span,
    };
    let empty_module = |enums: Vec<HirEnum>| HirModule {
        instances: Vec::new(),
        imports: Vec::new(),
        structs: Vec::new(),
        enums,
        functions: Vec::new(),
        tests: Vec::new(),
        span,
    };
    let result_local = SymbolId::from_index(50);
    let input_local = SymbolId::from_index(60);
    let result_template = HirEnum {
        is_specialization: false,
        symbol: result_local,
        name: "Result[int, InputError]".to_owned(),
        is_pub: false,
        variants: vec![
            HirEnumVariant {
                name: "Ok".to_owned(),
                discriminant: 0,
                payload: vec![HirEnumField {
                    ty: Type::int(),
                    offset: 8,
                    span,
                }],
                span,
            },
            HirEnumVariant {
                name: "Err".to_owned(),
                discriminant: 1,
                payload: vec![HirEnumField {
                    ty: Type::Enum(input_local),
                    offset: 8,
                    span,
                }],
                span,
            },
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
        span,
    };
    let bundled =
        |path: Vec<String>, hir: HirModule, keys: Vec<(SymbolId, CanonicalType)>| BundledHir {
            path,
            hir,
            symbol_count: 10,
            enum_keys: keys.into_iter().collect(),
            bindings: Default::default(),
            external_targets: std::collections::HashMap::new(),
        };
    let (merged, _) = merge_hir_modules(
        empty_module(Vec::new()),
        5,
        &std::collections::HashMap::new(),
        vec![
            bundled(
                vec!["std".to_owned(), "io".to_owned()],
                empty_module(vec![result_template]),
                vec![
                    (
                        result_local,
                        CanonicalType::Result(
                            Box::new(CanonicalType::Primitive(Primitive::Int)),
                            Box::new(CanonicalType::Nominal(
                                yom_types::CompilerNominal::InputError,
                            )),
                        ),
                    ),
                    (
                        input_local,
                        CanonicalType::Nominal(yom_types::CompilerNominal::InputError),
                    ),
                ],
            ),
            bundled(
                vec!["std".to_owned(), "convert".to_owned()],
                empty_module(vec![unit_variants(SymbolId::from_index(70))]),
                vec![(
                    SymbolId::from_index(70),
                    CanonicalType::Nominal(yom_types::CompilerNominal::InputError),
                )],
            ),
        ],
        &std::collections::HashMap::new(),
        Default::default(),
    );
    let input_defs: Vec<_> = merged
        .enums
        .iter()
        .filter(|definition| definition.name == "InputError")
        .collect();
    assert_eq!(input_defs.len(), 1, "{input_defs:?}");
    assert_eq!(input_defs[0].variants.len(), 6);
    let fresh_input = input_defs[0].symbol;
    assert_eq!(fresh_input.index(), 26, "fresh IDs beyond ordinary ranges");
    let result_def = merged
        .enums
        .iter()
        .find(|definition| definition.name == "Result[int, InputError]")
        .expect("merged Result definition");
    assert_eq!(result_def.symbol.index(), 25);
    let err_variant = result_def
        .variants
        .iter()
        .find(|variant| variant.name == "Err")
        .expect("Err variant");
    assert_eq!(err_variant.payload.len(), 1);
    assert_eq!(
        err_variant.payload[0].ty,
        Type::Enum(fresh_input),
        "template payload remapped to the one merged InputError"
    );
}

#[test]
fn trusted_private_operations_are_typed_and_impure() {
    // Direct checker coverage for the dedicated builtin targets:
    // resolution binds them only under the capability, and the
    // checker applies ordinary arity/mode/type/purity rules.
    let checked_codes = |source: &str, operation: TrustedPrivateOp| -> Vec<String> {
        let parsed = parse_source(source);
        let resolved = resolve_module_with_trusted_ops(&parsed.module, &[operation]);
        assert!(
            resolved.diagnostics.is_empty(),
            "{source:?} resolution: {:?}",
            resolved.diagnostics
        );
        check_module(&parsed.module, &resolved.resolution)
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect()
    };
    // Positive shape: the exact reviewed return type checks clean.
    let codes = checked_codes(
        concat!(
            "fn f() -> Result[string, InputError]:\n",
            "    return __read_line()\n",
        ),
        TrustedPrivateOp::ReadLine,
    );
    assert!(codes.is_empty(), "{codes:?}");
    for (label, source, operation, expected) in [
        (
            "byte-arity",
            "fn f(text: string) -> int:\n    return __byte_at(text)\n",
            TrustedPrivateOp::ByteAt,
            "E2010",
        ),
        (
            "byte-arg-type",
            "fn f() -> int:\n    return __byte_at(1, 0)\n",
            TrustedPrivateOp::ByteAt,
            "E2005",
        ),
        (
            "byte-arg-mode",
            "fn f(text: string) -> int:\n    return __byte_at(mut text, 0)\n",
            TrustedPrivateOp::ByteAt,
            "E2010",
        ),
        (
            "byte-in-requires",
            concat!(
                "fn f(text: string) -> bool:\n",
                "    requires __byte_at(text, 0) == 65\n    return true\n",
            ),
            TrustedPrivateOp::ByteAt,
            "E2013",
        ),
        (
            "readline-in-requires",
            concat!(
                "fn f() -> bool:\n",
                "    requires __read_line() == __read_line()\n    return true\n",
            ),
            TrustedPrivateOp::ReadLine,
            "E2013",
        ),
        (
            "write-stdout-arity",
            "fn f() -> int:\n    return __write_stdout()\n",
            TrustedPrivateOp::WriteStdout,
            "E2010",
        ),
        (
            "write-stdout-type",
            "fn f() -> int:\n    return __write_stdout(1)\n",
            TrustedPrivateOp::WriteStdout,
            "E2005",
        ),
        (
            "write-stdout-mode",
            "fn f(text: string) -> int:\n    return __write_stdout(mut text)\n",
            TrustedPrivateOp::WriteStdout,
            "E2010",
        ),
        (
            "write-stderr-arity",
            "fn f() -> int:\n    return __write_stderr(\"a\", \"b\")\n",
            TrustedPrivateOp::WriteStderr,
            "E2010",
        ),
        (
            "write-in-requires",
            concat!(
                "fn f(text: string) -> bool:\n",
                "    requires __write_stdout(text) >= 0\n    return true\n",
            ),
            TrustedPrivateOp::WriteStdout,
            "E2013",
        ),
        (
            "unix-arity",
            "fn f(x: int) -> int:\n    return __unix_ns(x)\n",
            TrustedPrivateOp::UnixNs,
            "E2010",
        ),
        (
            "monotonic-arity",
            "fn f() -> int:\n    return __monotonic_ns(1)\n",
            TrustedPrivateOp::MonotonicNs,
            "E2010",
        ),
        (
            "clock-in-requires",
            "fn f() -> bool:\n    requires __unix_ns() > 0\n    return true\n",
            TrustedPrivateOp::UnixNs,
            "E2013",
        ),
        (
            "decode-arity",
            "fn f() -> string:\n    return __decode_utf8()\n",
            TrustedPrivateOp::DecodeUtf8,
            "E2010",
        ),
        (
            "decode-type",
            "fn f() -> string:\n    return __decode_utf8(\"x\")\n",
            TrustedPrivateOp::DecodeUtf8,
            "E2005",
        ),
        (
            "encode-arity",
            "fn f() -> buffer:\n    return __encode_utf8()\n",
            TrustedPrivateOp::EncodeUtf8,
            "E2010",
        ),
        (
            "encode-type",
            "fn f() -> buffer:\n    return __encode_utf8(1)\n",
            TrustedPrivateOp::EncodeUtf8,
            "E2005",
        ),
        (
            "slice-arity",
            "fn f(text: string) -> string:\n    return __slice(text, 0)\n",
            TrustedPrivateOp::Slice,
            "E2010",
        ),
        (
            "slice-mode",
            "fn f(text: string) -> string:\n    return __slice(mut text, 0, 1)\n",
            TrustedPrivateOp::Slice,
            "E2010",
        ),
    ] {
        let codes = checked_codes(source, operation);
        assert!(
            codes.iter().any(|code| code == expected),
            "{label}: expected {expected} in {codes:?}"
        );
    }
}

#[test]
fn discarded_trusted_read_line_is_e2025() {
    // A bare `__read_line()` statement inside trusted Yom lowers
    // with a destination temporary (never a destination-less call),
    // so the mandatory Result-handling pass sees the production and
    // reports its loss as E2025, exactly like a bare public
    // `io.read_line()`. Returning it transfers the outcome cleanly.
    let handling_codes = |source: &str| -> Vec<String> {
        let parsed = parse_source(source);
        let resolved =
            resolve_module_with_trusted_ops(&parsed.module, &[TrustedPrivateOp::ReadLine]);
        assert!(
            resolved.diagnostics.is_empty(),
            "resolution: {:?}",
            resolved.diagnostics
        );
        let checked = check_module(&parsed.module, &resolved.resolution);
        assert!(
            checked.diagnostics.is_empty(),
            "checking: {:?}",
            checked.diagnostics
        );
        let hir =
            lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
        let mir = lower_mir(&hir).expect("MIR lowers");
        validate_result_handling(&mir)
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect()
    };
    let codes = handling_codes("fn main():\n    __read_line()\n");
    assert_eq!(codes, ["E2025"], "{codes:?}");
    let codes = handling_codes("fn f() -> Result[string, InputError]:\n    return __read_line()\n");
    assert!(codes.is_empty(), "{codes:?}");
}
