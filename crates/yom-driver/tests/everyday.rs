//! Phase 3 everyday simplicity tests (P3.22): fixed-array `len`,
//! decimal `to_string(int)` and `else if` chains execute identically
//! in the interpreter and native backends, user names `len`/`to_string`
//! keep their resolved meaning, and invalid uses report stable user
//! diagnostics through the full pipeline with no artifact produced.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, TrapKind, VerifiedMir, lower_module,
    verify_module,
};
use yom_ownership::validate_module;
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::SourceMap;
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-3")
        .join("everyday")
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
            "yom-everyday-{label}-{}-{counter}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.path.join(name);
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
    let id = sources.add_file("everyday.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    // Shadow warnings (`W2001`, P3.25) do not block verification.
    assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

/// Asserts the exact full-pipeline diagnostic list (code, message and
/// span text), that it is a user diagnostic, and that no executable
/// artifact is produced for the rejected program.
fn assert_exact_diagnostics(label: &str, source: &str, expected: &[(&str, &str, &str)]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let actual: Vec<(String, String, String)> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.code.as_str().to_owned(),
                diagnostic.message.clone(),
                span_text(source, diagnostic).to_owned(),
            )
        })
        .collect();
    let expected: Vec<(String, String, String)> = expected
        .iter()
        .map(|(code, message, span)| (code.to_string(), message.to_string(), span.to_string()))
        .collect();
    assert_eq!(actual, expected, "{label}");
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    let executable = temp.join(&executable_name("program-bin"));
    let build = build_file(&path, &executable);
    assert!(build.has_errors(), "{label}: build must fail");
    assert!(build.artifact.is_none(), "{label}: no artifact on error");
    assert!(!executable.exists(), "{label}: no executable file on error");
}

/// Asserts a user diagnostic with the given code and message fragment
/// at the given span text (used for ownership-stage rejections, which
/// may legitimately report the same root cause more than once).
fn assert_user_diagnostic(label: &str, source: &str, code: &str, message: &str, span: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    assert!(
        outcome.diagnostics.iter().any(|diagnostic| {
            diagnostic.code.as_str() == code
                && diagnostic.message.contains(message)
                && span_text(source, diagnostic) == span
        }),
        "{label}: expected {code} containing {message:?} at {span:?}, got {:?}",
        outcome
            .diagnostics
            .iter()
            .map(|diagnostic| (
                diagnostic.code.as_str(),
                diagnostic.message.as_str(),
                span_text(source, diagnostic),
            ))
            .collect::<Vec<_>>()
    );
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
    );
    let executable = temp.join(&executable_name("program-bin"));
    let build = build_file(&path, &executable);
    assert!(build.artifact.is_none(), "{label}: no artifact on error");
    assert!(!executable.exists(), "{label}: no executable file on error");
}

fn run_source(label: &str, source: &str) -> ExecutionResult {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let (_sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    let native_stdout = String::from_utf8_lossy(&native.stdout).into_owned();
    assert_eq!(
        interpreted.stdout, native_stdout,
        "{label}: interpreter/native stdout differ"
    );
    let native_stderr = String::from_utf8_lossy(&native.stderr).into_owned();
    match &interpreted.outcome {
        ExecutionOutcome::Exited { code } => {
            assert_eq!(
                native.status.code(),
                Some(i32::from(*code)),
                "{label}: exit status differs (stderr: {native_stderr})"
            );
            assert!(
                native_stderr.is_empty(),
                "{label}: normal run wrote stderr: {native_stderr}"
            );
        }
        ExecutionOutcome::Trapped { kind, .. } => {
            assert!(
                !native.status.success(),
                "{label}: native run should fail on trap {kind:?}"
            );
            let expected = format!("fatal error: {}", kind.message());
            assert!(
                native_stderr.contains(&expected),
                "{label}: expected {expected:?} in stderr, got {native_stderr:?}"
            );
        }
        other => panic!("{label}: unexpected interpreter outcome {other:?}"),
    }
    interpreted
}

fn assert_stdout(label: &str, source: &str, expected: &str) {
    let result = run_source(label, source);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Exited { code: 0 },
        "{label}: outcome"
    );
    assert_eq!(result.stdout, expected, "{label}: stdout");
}

fn assert_trap(
    label: &str,
    source: &str,
    expected: TrapKind,
    expected_stdout: &str,
    expected_span_text: &str,
) {
    let (sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert!(!native.status.success(), "{label}: native must abort");
    assert_eq!(
        String::from_utf8_lossy(&native.stdout),
        expected_stdout,
        "{label}: native stdout"
    );
    let stderr = String::from_utf8_lossy(&native.stderr);
    let expected_prefix = format!("fatal error: {}", expected.message());
    assert!(
        stderr.contains(&expected_prefix),
        "{label}: expected {expected_prefix:?} in native stderr, got {stderr:?}"
    );
    assert_eq!(interpreted.stdout, expected_stdout, "{label}: stdout");
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected, "{label}: trap kind");
            let span = span.expect("trap span");
            let file = sources.file(span.file()).expect("span file");
            assert_eq!(
                &file.text()[span.start()..span.end()],
                expected_span_text,
                "{label}: trap span"
            );
        }
        other => panic!("{label}: expected trap, got {other:?}"),
    }
}

#[test]
fn valid_fixture_executes_on_both_backends() {
    let source = fs::read_to_string(fixtures_dir().join("valid.yom")).expect("fixture readable");
    let result = run_source("valid-fixture", &source);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(
        result.stdout,
        "3\n0\n-42\n-9223372036854775808\n9223372036854775807\nmiddle\n"
    );
}

#[test]
fn len_of_projected_and_string_arrays_leaves_them_usable() {
    // Projected field arrays (nested array *types* are a pre-existing
    // E2006 rejection, unrelated to P3.22) and string arrays stay
    // usable after len reads them.
    assert_stdout(
        "len-projected-strings",
        concat!(
            "struct Holder:\n",
            "    values: [int; 2]\n",
            "fn main():\n",
            "    let holders: [Holder; 3] = [Holder { values: [1, 2] }, Holder { values: [3, 4] }, Holder { values: [5, 6] }]\n",
            "    print(len(holders))\n",
            "    print(len(holders[0].values))\n",
            "    print(holders[1].values[1])\n",
            "    let names: [string; 2] = [\"a\", \"bb\"]\n",
            "    print(len(names))\n",
            "    print(names[0])\n",
            "    print(names[1])\n",
            "    print(string_len(names[1]))\n",
            "    print(len(names))\n",
        ),
        "3\n2\n4\n2\na\nbb\n2\n2\n",
    );
}

#[test]
fn len_evaluates_its_argument_exactly_once() {
    // A side-effecting producer runs once for len, and its temporary
    // array is cleaned up, leaving no net live allocations.
    assert_stdout(
        "len-once",
        concat!(
            "fn make_values() -> [int; 3]:\n",
            "    print(\"make\")\n",
            "    return [10, 20, 30]\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    if true:\n",
            "        print(len(make_values()))\n",
            "    print(live_allocations() - base)\n",
        ),
        "make\n3\n0\n",
    );
}

#[test]
fn len_projected_index_out_of_bounds_traps_on_both_backends() {
    assert_trap(
        "len-oob",
        concat!(
            "struct Holder:\n",
            "    values: [int; 2]\n",
            "fn main():\n",
            "    let holders: [Holder; 2] = [Holder { values: [1, 2] }, Holder { values: [3, 4] }]\n",
            "    print(len(holders[3].values))\n",
        ),
        TrapKind::BoundsCheck,
        "",
        "holders[3]",
    );
}

#[test]
fn to_string_results_follow_ordinary_ownership() {
    // Owned concatenation, return, transfer and repeated conversion
    // with zero net live allocations inside the block.
    assert_stdout(
        "to-string-owned",
        concat!(
            "fn label(n: int) -> string:\n",
            "    return \"n=\" + to_string(n)\n",
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    if true:\n",
            "        var i = 0\n",
            "        while i < 3:\n",
            "            let s = to_string(i * 7 - 7)\n",
            "            print(s)\n",
            "            i += 1\n",
            "        let text = label(42)\n",
            "        consume(move text)\n",
            "        let combined = \"v=\" + to_string(-1)\n",
            "        print(combined)\n",
            "        print(string_len(combined))\n",
            "    print(live_allocations() - base)\n",
        ),
        "-7\n0\n7\nn=42\nv=-1\n4\n0\n",
    );
}

#[test]
fn else_if_evaluates_in_order_and_only_first_match() {
    // Middle branch matches; the later condition would trap if evaluated.
    assert_stdout(
        "else-if-middle",
        concat!(
            "fn main():\n",
            "    let x = 2\n",
            "    if x == 1:\n",
            "        print(\"one\")\n",
            "    else if x == 2:\n",
            "        print(\"two\")\n",
            "    else if 10 / (x - 2) == 5:\n",
            "        print(\"three\")\n",
            "    else:\n",
            "        print(\"other\")\n",
        ),
        "two\n",
    );
    // First match wins and later conditions are not evaluated.
    assert_stdout(
        "else-if-first-skips",
        concat!(
            "fn touch() -> bool:\n",
            "    print(\"touch\")\n",
            "    return true\n",
            "fn main():\n",
            "    if true:\n",
            "        print(\"first\")\n",
            "    else if touch():\n",
            "        print(\"second\")\n",
            "    else:\n",
            "        print(\"other\")\n",
        ),
        "first\n",
    );
    // No arm matches and there is no final else.
    assert_stdout(
        "else-if-none",
        concat!(
            "fn main():\n",
            "    let x = 9\n",
            "    if x == 1:\n",
            "        print(\"one\")\n",
            "    else if x == 2:\n",
            "        print(\"two\")\n",
            "    print(\"after\")\n",
        ),
        "after\n",
    );
    // Final else handles the no-match case of a longer ladder.
    assert_stdout(
        "else-if-final",
        concat!(
            "fn main():\n",
            "    let x = 9\n",
            "    if x == 1:\n",
            "        print(\"one\")\n",
            "    else if x == 2:\n",
            "        print(\"two\")\n",
            "    else:\n",
            "        print(\"fallback\")\n",
        ),
        "fallback\n",
    );
}

#[test]
fn else_if_arms_have_their_own_scopes_and_legacy_nesting_still_works() {
    assert_stdout(
        "else-if-scopes",
        concat!(
            "fn main():\n",
            "    var x = 0\n",
            "    if false:\n",
            "        let y = 1\n",
            "        x = y\n",
            "    else if true:\n",
            "        let y = 2\n",
            "        x = y\n",
            "    else:\n",
            "        let y = 3\n",
            "        x = y\n",
            "    let y = 9\n",
            "    print(x)\n",
            "    print(y)\n",
        ),
        "2\n9\n",
    );
    // The expanded nested-else spelling remains valid and equivalent.
    assert_stdout(
        "legacy-nested-else",
        concat!(
            "fn classify(score: int) -> string:\n",
            "    if score >= 90:\n",
            "        return \"A\"\n",
            "    else:\n",
            "        if score >= 80:\n",
            "            return \"B\"\n",
            "        else:\n",
            "            return \"F\"\n",
            "fn main():\n",
            "    print(classify(85))\n",
        ),
        "B\n",
    );
}

#[test]
fn grade_boundaries_at_each_threshold() {
    assert_stdout(
        "grade-boundaries",
        concat!(
            "fn grade_for(score: int) -> string:\n",
            "    if score >= 90:\n",
            "        return \"A\"\n",
            "    else if score >= 80:\n",
            "        return \"B\"\n",
            "    else if score >= 70:\n",
            "        return \"C\"\n",
            "    else if score >= 60:\n",
            "        return \"D\"\n",
            "    else:\n",
            "        return \"F\"\n",
            "fn main():\n",
            "    let scores: [int; 8] = [90, 89, 80, 79, 70, 69, 60, 59]\n",
            "    var index = 0\n",
            "    while index < len(scores):\n",
            "        print(grade_for(scores[index]))\n",
            "        index += 1\n",
        ),
        "A\nB\nB\nC\nC\nD\nD\nF\n",
    );
}

#[test]
fn user_len_and_to_string_win_over_the_fallback() {
    assert_stdout(
        "user-names",
        concat!(
            "fn len(values: [int; 3]) -> int:\n",
            "    return 99\n",
            "fn to_string(n: int) -> string:\n",
            "    return \"user\"\n",
            "fn main():\n",
            "    let values: [int; 3] = [1, 2, 3]\n",
            "    print(len(values))\n",
            "    print(to_string(42))\n",
        ),
        "99\nuser\n",
    );
    // A forward user declaration (after the use) also wins.
    assert_stdout(
        "user-names-forward",
        concat!(
            "fn main():\n",
            "    let values: [int; 2] = [1, 2]\n",
            "    print(len(values))\n",
            "fn len(values: [int; 2]) -> int:\n",
            "    return 77\n",
        ),
        "77\n",
    );
    // A local named len shadows the fallback only inside its scope.
    assert_stdout(
        "local-shadow",
        concat!(
            "fn main():\n",
            "    let values: [int; 3] = [1, 2, 3]\n",
            "    print(len(values))\n",
            "    if true:\n",
            "        let len = 5\n",
            "        print(len)\n",
            "    print(len(values))\n",
        ),
        "3\n5\n3\n",
    );
}

#[test]
fn wrong_argument_types_report_exact_diagnostics() {
    assert_exact_diagnostics(
        "len-int",
        "fn main():\n    print(len(1))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `int`",
            "1",
        )],
    );
    assert_exact_diagnostics(
        "len-string",
        "fn main():\n    print(len(\"x\"))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `string`",
            "\"x\"",
        )],
    );
    assert_exact_diagnostics(
        "len-buffer",
        "fn main():\n    let b = buffer_new()\n    print(len(b))\n",
        &[(
            "E2005",
            "`len` expects a fixed-size array, found `buffer`",
            "b",
        )],
    );
    assert_exact_diagnostics(
        "to-string-bool",
        "fn main():\n    print(to_string(true))\n",
        &[("E2005", "expected `int`, found `bool`", "true")],
    );
    assert_exact_diagnostics(
        "to-string-string",
        "fn main():\n    print(to_string(\"x\"))\n",
        &[("E2005", "expected `int`, found `string`", "\"x\"")],
    );
}

#[test]
fn arity_and_argument_modes_report_exact_diagnostics() {
    assert_exact_diagnostics(
        "len-arity0",
        "fn main():\n    print(len())\n",
        &[("E2010", "`len` expects 1 argument(s), found 0", "len()")],
    );
    assert_exact_diagnostics(
        "len-arity2",
        "fn main():\n    let a: [int; 1] = [1]\n    print(len(a, a))\n",
        &[("E2010", "`len` expects 1 argument(s), found 2", "len(a, a)")],
    );
    assert_exact_diagnostics(
        "to-string-arity0",
        "fn main():\n    print(to_string())\n",
        &[(
            "E2010",
            "`to_string` expects 1 argument(s), found 0",
            "to_string()",
        )],
    );
    assert_exact_diagnostics(
        "to-string-arity2",
        "fn main():\n    print(to_string(1, 2))\n",
        &[(
            "E2010",
            "`to_string` expects 1 argument(s), found 2",
            "to_string(1, 2)",
        )],
    );
    assert_exact_diagnostics(
        "len-mut-arg",
        "fn main():\n    var a: [int; 1] = [1]\n    print(len(mut a))\n",
        &[(
            "E2010",
            "`len` does not accept a `mut` argument; builtin arguments are plain reads",
            "mut a",
        )],
    );
    assert_exact_diagnostics(
        "to-string-move-arg",
        "fn main():\n    var n = 1\n    print(to_string(move n))\n",
        &[(
            "E2010",
            "`to_string` does not accept a `move` argument; builtin arguments are plain reads",
            "move n",
        )],
    );
}

#[test]
fn shadowed_names_are_not_callable_builtins() {
    // P3.25: each shadow warns (`W2001`) at its declaration and the
    // call still errors by the shadow's user identity.
    assert_exact_diagnostics(
        "local-len-call",
        "fn main():\n    let len = 5\n    print(len([1, 2, 3]))\n",
        &[
            (
                "W2001",
                "`len` hides the built-in `len`; consider renaming this declaration",
                "len",
            ),
            ("E2010", "`len` is not callable", "len"),
        ],
    );
    assert_exact_diagnostics(
        "param-to-string-call",
        concat!(
            "fn show(to_string: int):\n",
            "    print(to_string(1))\n",
            "fn main():\n",
            "    show(3)\n",
        ),
        &[
            (
                "W2001",
                "`to_string` hides the built-in `to_string`; consider renaming this declaration",
                "to_string",
            ),
            ("E2010", "`to_string` is not callable", "to_string"),
        ],
    );
    // A user `len` keeps user-function checking, not builtin checking.
    assert_exact_diagnostics(
        "user-len-wrong-type",
        concat!(
            "fn len(n: int) -> int:\n",
            "    return n\n",
            "fn main():\n",
            "    print(len(\"x\"))\n",
        ),
        &[
            (
                "W2001",
                "`len` hides the built-in `len`; consider renaming this declaration",
                "len",
            ),
            ("E2005", "expected `int`, found `string`", "\"x\""),
        ],
    );
    // Bare fallback names are not values, like the older builtins.
    assert_exact_diagnostics(
        "bare-len-value",
        "fn main():\n    let x = len\n",
        &[(
            "E2010",
            "`len` is not a value; call it with `(...)` where applicable",
            "len",
        )],
    );
}

#[test]
fn contracts_do_not_admit_len_or_to_string() {
    assert_exact_diagnostics(
        "len-in-requires",
        concat!(
            "fn first(values: [int; 3]) -> int:\n",
            "    requires len(values) == 3\n",
            "    return values[0]\n",
            "fn main():\n",
            "    print(first([1, 2, 3]))\n",
        ),
        &[(
            "E2013",
            "contract expressions must be pure; calls are not allowed in contracts",
            "len(values)",
        )],
    );
    assert_exact_diagnostics(
        "to-string-in-ensures",
        concat!(
            "fn label(n: int) -> string:\n",
            "    ensures to_string(n) == \"x\"\n",
            "    return \"x\"\n",
            "fn main():\n",
            "    print(label(1))\n",
        ),
        &[(
            "E2013",
            "contract expressions must be pure; calls are not allowed in contracts",
            "to_string(n)",
        )],
    );
    // A default selected by a predicate is still not pure, while the
    // same default in ordinary construction evaluates normally.
    assert_exact_diagnostics(
        "to-string-in-selected-default",
        concat!(
            "struct S:\n",
            "    x: string = to_string(42)\n",
            "    y: int\n",
            "fn check() -> bool:\n",
            "    requires S { y: 1 }.x == \"42\"\n",
            "    return true\n",
            "fn main():\n",
            "    print(check())\n",
        ),
        &[(
            "E2013",
            "contract expressions must be pure; calls are not allowed in contracts",
            "to_string(42)",
        )],
    );
}

#[test]
fn moved_and_uninitialized_len_inputs_are_rejected() {
    assert_user_diagnostic(
        "len-moved",
        concat!(
            "fn main():\n",
            "    var values: [string; 2] = [\"a\", \"b\"]\n",
            "    var other = values\n",
            "    print(len(values))\n",
            "    print(other[0])\n",
        ),
        "E2001",
        "use of moved value `values` in builtin argument",
        "len(values)",
    );
    assert_user_diagnostic(
        "len-uninitialized",
        concat!(
            "fn main():\n",
            "    var values: [int; 2]\n",
            "    print(len(values))\n",
        ),
        "E2015",
        "use of partially initialized aggregate `values` in call argument",
        "len(values)",
    );
}
