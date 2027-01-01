//! Length observation driver tests (ADR-045, F05-04A): resolved
//! builtin `buffer_len`/`string_len` observations run identically
//! in the interpreter and native backends through the enforcing
//! pipeline — requires/ensures, `old(...)` entry captures, struct
//! and resource invariants, loop invariants, inherited trait
//! clauses, generic specializations, guarded `Result` outcomes
//! and `take` ownership — while foreign, conversion and
//! selected-default impurities keep their exact diagnostics.
//! Two-module provenance is covered in the driver unit tests
//! (`modules::interactive::observations`), where the full
//! pipeline analysis is available to both backends.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::Severity;
use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    AggregateFacts, CollectionFacts, ExecutionOutcome, ExecutionResult, Interpreter,
    ObservationFacts, SignatureFacts, TrapKind, VerifiedMir, lower_module,
    verify_module_with_observation_facts,
};
use yom_ownership::{validate_module, validate_result_handling};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceMap};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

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
            "yom-observations-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.path.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("temp parent creates");
        }
        fs::write(&path, source).expect("source writes");
        path
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn verified_module(source: &str) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("observations.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        !resolved
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(
        !checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error),
        "{:?}",
        checked.diagnostics
    );
    let mut hir =
        lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    yom_hir::monomorphize(&mut hir).expect("monomorphizes");
    let facts = ObservationFacts::from_hir_module(&hir);
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {:?}", ownership);
    let handling = validate_result_handling(&mir);
    assert!(handling.is_empty(), "result handling: {:?}", handling);
    let verified = verify_module_with_observation_facts(
        &mir,
        None,
        &Default::default(),
        &CollectionFacts::default(),
        &AggregateFacts::default(),
        &SignatureFacts::default(),
        &facts,
    )
    .expect("MIR verifies with observation facts");
    (sources, verified)
}

fn line_column(sources: &SourceMap, span: yom_source::SourceSpan) -> (usize, usize) {
    let file: &SourceFile = sources.file(span.file()).expect("span file exists");
    let position = file.line_column(span.start());
    (position.line, position.column)
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("needle {needle:?} present"))
        + 1
}

fn interpret(source: &str) -> (ExecutionResult, Option<(usize, usize)>) {
    let (sources, verified) = verified_module(source);
    let result = Interpreter::new().run_main(&verified);
    let position = match &result.outcome {
        ExecutionOutcome::Trapped {
            span: Some(span), ..
        } => Some(line_column(&sources, *span)),
        _ => None,
    };
    (result, position)
}

fn build_and_run(source: &str, label: &str) -> Output {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors() && !outcome.internal,
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    Command::new(&executable)
        .output()
        .expect("native executable runs")
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

fn assert_stdout(label: &str, source: &str, expected: &str) {
    let native = build_and_run(source, label);
    assert!(native.status.success(), "{label}: native failed: {native:?}");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected,
        "{label}: native stdout"
    );
    assert_eq!(
        String::from_utf8_lossy(&native.stderr),
        "",
        "{label}: native stderr"
    );
    let (interpreted, _) = interpret(source);
    assert!(
        matches!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 }),
        "{label}: interpreter did not exit successfully: {:?}",
        interpreted.outcome
    );
    assert_eq!(interpreted.stdout, expected, "{label}: interpreter stdout");
}

/// Asserts a contract trap at the clause containing `needle` on
/// both backends, with the exact native fatal line shape.
fn assert_contract_trap(
    label: &str,
    source: &str,
    expected_stdout: &str,
    category: &str,
    kind: TrapKind,
    function: &str,
    needle: &str,
) {
    let line = line_of(source, needle);
    let native = build_and_run(source, label);
    assert!(!native.status.success(), "{label}: native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    assert_eq!(
        first_line(&native.stderr),
        format!("fatal error: {category} failed in function `{function}` at line {line}, column 5"),
        "{label}: native fatal line"
    );
    let (interpreted, position) = interpret(source);
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped {
            kind: actual,
            span,
        } => {
            assert_eq!(actual, kind, "{label}: interpreter trap kind");
            assert!(span.is_some(), "{label}: interpreter trap span");
            assert_eq!(position, Some((line, 5)), "{label}: interpreter trap span");
        }
        other => panic!("{label}: expected interpreter trap, got {other:?}"),
    }
}

fn assert_single_error_span(source: &str, label: &str, code: &str, slice: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(!outcome.internal, "{label}: diagnostic must not be internal");
    let errors: Vec<_> = outcome
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{label}: {:?}", outcome.diagnostics);
    let diagnostic = errors[0];
    assert_eq!(diagnostic.code.as_str(), code, "{label}");
    let span = diagnostic.span.expect("diagnostic carries a span");
    assert_eq!(
        &source[span.start()..span.end()],
        slice,
        "{label}: primary span"
    );
}

#[test]
fn observation_lengths_append_old_and_marker_once_both_backends() {
    let source = concat!(
        "fn mark() -> int:\n",
        "    print(\"marker\")\n",
        "    return 3\n",
        "fn measure(b: buffer) -> int:\n",
        "    ensures result == buffer_len(b)\n",
        "    return buffer_len(b)\n",
        "fn append(mut b: buffer) -> int:\n",
        "    requires buffer_len(b) == 2\n",
        "    ensures old(buffer_len(b)) == 2\n",
        "    ensures buffer_len(b) == 3\n",
        "    ensures result == 3\n",
        "    buffer_push(b, 65)\n",
        "    return mark()\n",
        "fn measure_text(s: string) -> int:\n",
        "    ensures result == string_len(s)\n",
        "    ensures old(string_len(s)) == result\n",
        "    return string_len(s)\n",
        "fn main():\n",
        "    var empty = buffer_new()\n",
        "    print(measure(empty))\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    print(measure(bytes))\n",
        "    print(append(mut bytes))\n",
        "    print(buffer_len(bytes))\n",
        "    let text = \"é\\0\"\n",
        "    print(measure_text(text))\n",
        "    print(string_len(text))\n",
    );
    // Lengths 0 and 2 for empty and 00 ff; append sees old=2 and
    // final=3, its return marker prints exactly once, and the
    // counted string "é\0" is 3 bytes (2 for é, 1 for NUL).
    assert_stdout(
        "lengths-append",
        source,
        "0\n2\nmarker\n3\n3\n3\n3\n",
    );
}

#[test]
fn observation_wrong_result_and_precondition_trap_at_clause() {
    let wrong = concat!(
        "fn measure(b: buffer) -> int:\n",
        "    ensures result == buffer_len(b)\n",
        "    return buffer_len(b) + 1\n",
        "fn main():\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    print(measure(bytes))\n",
    );
    assert_contract_trap(
        "wrong-result",
        wrong,
        "",
        "postcondition",
        TrapKind::PostconditionFailed,
        "measure",
        "ensures result == buffer_len(b)",
    );

    let precondition = concat!(
        "fn need(b: buffer) -> int:\n",
        "    requires buffer_len(b) == 2\n",
        "    ensures result == buffer_len(b)\n",
        "    return buffer_len(b)\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    var empty = buffer_new()\n",
        "    print(need(empty))\n",
    );
    assert_contract_trap(
        "precondition",
        precondition,
        "before\n",
        "precondition",
        TrapKind::PreconditionFailed,
        "need",
        "requires buffer_len(b) == 2",
    );
}

#[test]
fn observation_struct_invariant_and_resource_invariant_both_backends() {
    let structure = concat!(
        "struct Holder:\n",
        "    text: string\n",
        "    invariant string_len(self.text) == 2\n",
        "    fn measure(self) -> int:\n",
        "        return string_len(self.text)\n",
        "fn main():\n",
        "    let holder = Holder { text: \"ab\" }\n",
        "    print(holder.measure())\n",
    );
    assert_stdout("struct-invariant", structure, "2\n");

    let resource = concat!(
        "resource Bag:\n",
        "    data: buffer\n",
        "    invariant buffer_len(self.data) <= 2\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(buffer_len(self.data))\n",
        "\n",
        "fn main():\n",
        "    let bag = Bag { data: buffer_new() }\n",
        "    print(1)\n",
    );
    assert_stdout("resource-invariant", resource, "1\n0\n");

    let invalid = concat!(
        "struct Holder:\n",
        "    text: string\n",
        "    invariant string_len(self.text) == 2\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    let holder = Holder { text: \"abc\" }\n",
        "    print(9)\n",
    );
    assert_contract_trap(
        "struct-invariant-fails",
        invalid,
        "before\n",
        "invariant",
        TrapKind::InvariantFailed,
        "main",
        "invariant string_len(self.text) == 2",
    );
}

#[test]
fn observation_loop_invariant_both_backends_and_failure() {
    let positive = concat!(
        "fn fill(mut b: buffer):\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        invariant buffer_len(b) == i\n",
        "        buffer_push(b, 65)\n",
        "        i += 1\n",
        "fn main():\n",
        "    var b = buffer_new()\n",
        "    fill(mut b)\n",
        "    print(buffer_len(b))\n",
    );
    assert_stdout("loop-invariant", positive, "2\n");

    let failing = positive.replace(
        "invariant buffer_len(b) == i",
        "invariant buffer_len(b) == 1",
    );
    let line = line_of(&failing, "invariant buffer_len(b) == 1");
    let native = build_and_run(&failing, "loop-invariant-fails");
    assert!(!native.status.success(), "native should abort");
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: invariant failed in function `fill` at line {line}, column 9"
        ),
        "native fatal line"
    );
    let (interpreted, position) = interpret(&failing);
    assert_eq!(interpreted.stdout, "", "interpreter stdout");
    match interpreted.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::InvariantFailed,
            ..
        } => assert_eq!(position, Some((line, 9))),
        other => panic!("expected invariant trap, got {other:?}"),
    }
}

#[test]
fn observation_inherited_renamed_parameter_both_backends_and_trap() {
    let positive = concat!(
        "trait Measured:\n",
        "    fn measure(self, data: buffer) -> int\n",
        "        requires buffer_len(data) == 2\n",
        "        ensures old(buffer_len(data)) == 2\n",
        "        ensures result == 2\n",
        "struct Bag:\n",
        "    n: int\n",
        "impl Measured for Bag:\n",
        "    fn measure(self, payload: buffer) -> int:\n",
        "        return buffer_len(payload)\n",
        "fn main():\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    let bag = Bag { n: 0 }\n",
        "    print(bag.measure(bytes))\n",
    );
    assert_stdout("inherited-renamed", positive, "2\n");

    // The inherited `result` clause still traps at its trait
    // span when the implementation disagrees.
    let wrong = positive.replace(
        "return buffer_len(payload)",
        "return buffer_len(payload) + 1",
    );
    let line = line_of(&wrong, "ensures result == 2");
    let native = build_and_run(&wrong, "inherited-trap");
    assert!(!native.status.success(), "native should abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        "",
        "native stdout"
    );
    let fatal = first_line(&native.stderr);
    assert!(
        fatal.contains("postcondition failed") && fatal.contains(&format!("line {line}, column 9")),
        "native fatal line {fatal:?} should name the trait clause at line {line}"
    );
    let (interpreted, position) = interpret(&wrong);
    match interpreted.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::PostconditionFailed,
            ..
        } => assert_eq!(position, Some((line, 9))),
        other => panic!("expected postcondition trap, got {other:?}"),
    }
}

#[test]
fn observation_generic_specializations_both_backends_and_trap() {
    let positive = concat!(
        "struct Holder[T]:\n",
        "    item: T\n",
        "    text: string\n",
        "fn measure[A, B](x: Holder[A], y: Holder[B]) -> int:\n",
        "    ensures old(string_len(x.text)) == 2\n",
        "    ensures old(string_len(y.text)) == 3\n",
        "    return 0\n",
        "fn measure_buffer[T](b: buffer, x: T) -> int:\n",
        "    ensures old(buffer_len(b)) == 2\n",
        "    return 0\n",
        "fn main():\n",
        "    let a = Holder { item: \"keep\", text: \"ab\" }\n",
        "    let b = Holder { item: 7, text: \"abc\" }\n",
        "    print(measure(a, b))\n",
        "    let c = Holder { item: false, text: \"ab\" }\n",
        "    let d = Holder { item: \"last\", text: \"abc\" }\n",
        "    print(measure(c, d))\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    print(measure_buffer(bytes, 1))\n",
        "    print(measure_buffer(bytes, \"x\"))\n",
    );
    assert_stdout("generic-specializations", positive, "0\n0\n0\n0\n");

    let wrong = positive.replace("\"abc\"", "\"abcd\"");
    assert_contract_trap(
        "generic-trap",
        &wrong,
        "",
        "postcondition",
        TrapKind::PostconditionFailed,
        "measure",
        "ensures old(string_len(y.text)) == 3",
    );
}

#[test]
fn observation_guarded_ok_err_and_propagated_both_backends() {
    let source = concat!(
        "fn check(mut b: buffer, fail: bool) -> Result[int, int]:\n",
        "    ensures Result.Ok: old(buffer_len(b)) == 2 and buffer_len(b) == 3\n",
        "    ensures Result.Err: buffer_len(b) == 2\n",
        "    if fail:\n",
        "        return Result.Err(7)\n",
        "    buffer_push(b, 65)\n",
        "    return Result.Ok(3)\n",
        "fn relay(mut b: buffer, fail: bool) -> Result[int, int]:\n",
        "    ensures Result.Err: buffer_len(b) == 2\n",
        "    let value = check(mut b, fail)?\n",
        "    return Result.Ok(value)\n",
        "fn filled() -> buffer:\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    return bytes\n",
        "fn main():\n",
        "    var ok_bytes = filled()\n",
        "    match check(mut ok_bytes, false):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(error):\n",
        "            print(0 - error)\n",
        "    var err_bytes = filled()\n",
        "    match check(mut err_bytes, true):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(error):\n",
        "            print(0 - error)\n",
        "    var relay_bytes = filled()\n",
        "    match relay(mut relay_bytes, true):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(error):\n",
        "            print(0 - error)\n",
        "    var relay_ok = filled()\n",
        "    match relay(mut relay_ok, false):\n",
        "        case Result.Ok(value):\n",
        "            print(value)\n",
        "        case Result.Err(error):\n",
        "            print(0 - error)\n",
    );
    // Each inactive clause's predicate is false on the other
    // path (length 3 vs the Err clause's 2, length 2 vs the Ok
    // clause's 3) and is skipped, including on the propagated
    // `Err` exit through `?`.
    assert_stdout("guarded-ok-err-propagated", source, "3\n-7\n-7\n3\n");

    let wrong = source.replacen("buffer_len(b) == 3", "buffer_len(b) == 4", 1);
    let line = line_of(&wrong, "ensures Result.Ok:");
    let native = build_and_run(&wrong, "guarded-active-fails");
    assert!(!native.status.success(), "native should abort");
    assert_eq!(String::from_utf8_lossy(&native.stdout), "", "native stdout");
    assert_eq!(
        first_line(&native.stderr),
        format!(
            "fatal error: postcondition failed in function `check` at line {line}, column 5"
        ),
        "native fatal line"
    );
    let (interpreted, position) = interpret(&wrong);
    match interpreted.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::PostconditionFailed,
            ..
        } => assert_eq!(position, Some((line, 5))),
        other => panic!("expected postcondition trap, got {other:?}"),
    }
}

#[test]
fn observation_take_old_only_valid_and_post_move_live_read_is_e2001() {
    let positive = concat!(
        "fn keep(take b: buffer) -> buffer:\n",
        "    ensures old(buffer_len(b)) == 2\n",
        "    ensures buffer_len(result) == 2\n",
        "    return b\n",
        "fn main():\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    let kept = keep(move bytes)\n",
        "    print(buffer_len(kept))\n",
    );
    assert_stdout("take-old-only", positive, "2\n");

    let moved = concat!(
        "fn bad(take b: buffer) -> buffer:\n",
        "    ensures buffer_len(b) == 2\n",
        "    return b\n",
        "fn main():\n",
        "    var bytes = buffer_new()\n",
        "    buffer_push(bytes, 0)\n",
        "    buffer_push(bytes, 255)\n",
        "    let kept = bad(move bytes)\n",
        "    print(buffer_len(kept))\n",
    );
    assert_single_error_span(moved, "post-move-live-read", "E2001", "buffer_len(b)");
    let temp = TempDir::new("post-move-build");
    let path = temp.write("program.yom", moved);
    let executable = temp.join(&executable_name("program-bin"));
    let built = build_file(&path, &executable);
    assert!(built.has_errors(), "build unexpectedly succeeded");
    assert!(built.artifact.is_none(), "artifact produced");
    assert!(!executable.exists(), "executable produced");
}

#[test]
fn observation_public_example_both_backends() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/contract_lengths.yom");
    let source = fs::read_to_string(&path).expect("example readable");
    assert_stdout("public-example", &source, "0\n2\n3\n3\n3\n3\n");
    // The checked-in example also builds from its real path.
    let temp = TempDir::new("public-example-path");
    let executable = temp.join(&executable_name("contract-lengths"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors() && !outcome.internal,
        "example build: {:?}",
        outcome.diagnostics
    );
    assert_eq!(outcome.artifact.as_deref(), Some(executable.as_path()));
}

#[test]
fn observation_foreign_conversion_selected_default_and_resource_diagnostics() {
    assert_single_error_span(
        "import std.convert\n\nfn f(x: u8) -> int:\n    requires convert.to_int(x) > 0\n    return 1\n",
        "foreign-conversion",
        "E2013",
        "convert.to_int(x)",
    );
    assert_single_error_span(
        concat!(
            "fn make(n: int) -> int:\n",
            "    print(n)\n",
            "    return n\n",
            "struct S:\n",
            "    x: int = make(3)\n",
            "fn f() -> int:\n",
            "    requires S {}.x == 3\n",
            "    return 0\n",
        ),
        "selected-default",
        "E2013",
        "make(3)",
    );
    assert_single_error_span(
        concat!(
            "resource Ticket:\n",
            "    id: int\n",
            "\n",
            "    fn close(mut self):\n",
            "        print(self.id)\n",
            "\n",
            "fn f() -> int:\n",
            "    requires Ticket { id: 1 }.id == 1\n",
            "    return 0\n",
        ),
        "resource-Construction",
        "E2013",
        "Ticket { id: 1 }",
    );
}
