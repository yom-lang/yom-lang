//! P3.07 driver tests: exhaustive `match` executes identically in the
//! interpreter and native backends with leak-free exits, and negative
//! source programs keep stable user diagnostics with no artifact
//! (ADR-013).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    ExecutionOutcome, ExecutionResult, Interpreter, VerifiedMir, lower_module, verify_module,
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
        .join("match")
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
            "yom-match-{label}-{}-{counter}",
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
    let id = sources.add_file("match.yom", source);
    let file = sources.file(id).expect("file").clone();
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).expect("HIR lowers");
    let mir = lower_module(&hir).expect("MIR lowers");
    let ownership = validate_module(&mir);
    assert!(ownership.is_empty(), "ownership: {:?}", ownership);
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn check_outcome(source: &str, label: &str) -> (Vec<String>, Vec<String>, bool) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    let messages = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    (codes, messages, outcome.internal)
}

fn assert_codes(source: &str, label: &str, expected: &[&str]) {
    let (codes, messages, internal) = check_outcome(source, label);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}: {messages:?}");
    assert!(!internal, "{label}: diagnostic must not be internal");
}

fn assert_code_and_message(source: &str, label: &str, code: &str, message: &str) {
    let (codes, messages, internal) = check_outcome(source, label);
    assert!(!internal, "{label}: diagnostic must not be internal");
    assert!(
        codes
            .iter()
            .zip(messages.iter())
            .any(|(c, m)| c == code && m == message),
        "{label}: expected {code} `{message}`, got {codes:?} {messages:?}"
    );
}

fn assert_message_contains(source: &str, label: &str, code: &str, needle: &str) {
    let (codes, messages, internal) = check_outcome(source, label);
    assert!(!internal, "{label}: diagnostic must not be internal");
    assert!(
        codes
            .iter()
            .zip(messages.iter())
            .any(|(c, m)| c == code && m.contains(needle)),
        "{label}: expected {code} containing `{needle}`, got {codes:?} {messages:?}"
    );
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

const MESSAGE_PRELUDE: &str = concat!(
    "enum Message:\n",
    "    Empty = 4294967295\n",
    "    Text(string) = 7\n",
    "    Pair(int, int) = 0\n",
);

const SHAPE_PRELUDE: &str = concat!(
    "enum Shape:\n",
    "    Circle(float)\n",
    "    Rect(float, float)\n",
    "    Empty\n",
    "enum Color:\n",
    "    Red\n",
    "    Green\n",
    "    Blue\n",
);

#[test]
fn valid_fixture_parity_and_leak_free_exit() {
    let source = fs::read_to_string(fixtures_dir().join("valid.yom")).expect("fixture readable");
    let result = run_source("valid-fixture", &source);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "7\nhello\n0\n0\n");
}

#[test]
fn scrutinee_is_evaluated_exactly_once() {
    // The factory prints once; a per-arm re-evaluation would print
    // the marker more than once and change the sum.
    assert_stdout(
        "single-evaluation",
        &[
            MESSAGE_PRELUDE,
            "fn make(mut n: int) -> Message:\n",
            "    n += 1\n",
            "    print(n)\n",
            "    return Message.Pair(n, n + 10)\n",
            "fn main():\n",
            "    var n = 0\n",
            "    match make(mut n):\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    print(n)\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "1\n12\n1\n0\n",
    );
    // A one-variant enum still goes through dispatch (single edge),
    // and a `match` inside a `test` body lowers and verifies.
    assert_stdout(
        "single-variant-and-test-body",
        concat!(
            "enum Only:\n",
            "    One(string)\n",
            "fn main():\n",
            "    var o = Only.One(\"solo\")\n",
            "    match o:\n",
            "        case Only.One(s):\n",
            "            print(s)\n",
            "    print(live_allocations())\n",
            "test \"match in test\":\n",
            "    var o = Only.One(\"in-test\")\n",
            "    match o:\n",
            "        case Only.One(s):\n",
            "            assert s == \"in-test\"\n",
        ),
        "solo\n0\n",
    );
}

#[test]
fn copy_enum_scrutinee_stays_usable() {
    // Color and Shape are Copy: matching copies into the shell, so
    // the source binding remains usable afterwards (twice only
    // proves the copy; a move would reject the second match).
    assert_stdout(
        "copy-reuse",
        &[
            SHAPE_PRELUDE,
            "fn main():\n",
            "    var c = Color.Green\n",
            "    match c:\n",
            "        case Color.Red:\n",
            "            print(1)\n",
            "        case Color.Green:\n",
            "            print(2)\n",
            "        case Color.Blue:\n",
            "            print(3)\n",
            "    match c:\n",
            "        case Color.Red:\n",
            "            print(1)\n",
            "        case Color.Green:\n",
            "            print(2)\n",
            "        case Color.Blue:\n",
            "            print(3)\n",
            "    var s = Shape.Rect(2.0, 3.0)\n",
            "    match s:\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w * h)\n",
            "        case Shape.Empty:\n",
            "            print(0.0)\n",
            "    match s:\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w + h)\n",
            "        case Shape.Empty:\n",
            "            print(0.0)\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "2\n2\n6\n5\n2\n",
    );
}

#[test]
fn nested_enum_and_multiple_owned_fields() {
    // A nested enum payload, then a variant carrying a struct and a
    // string: every owned field transfers together and drops once.
    assert_stdout(
        "nested-and-multiple-fields",
        concat!(
            "enum Inner:\n",
            "    Num(int)\n",
            "    Word(string)\n",
            "    None\n",
            "enum Outer:\n",
            "    Box(Inner)\n",
            "    Empty\n",
            "struct Point:\n",
            "    x: int\n",
            "    y: int\n",
            "enum Held:\n",
            "    Full(Point, string)\n",
            "    Blank\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var o = Outer.Box(Inner.Num(41))\n",
            "    match o:\n",
            "        case Outer.Box(inner):\n",
            "            match inner:\n",
            "                case Inner.Num(n):\n",
            "                    print(n + 1)\n",
            "                case Inner.Word(w):\n",
            "                    print(w)\n",
            "                case Inner.None:\n",
            "                    print(0)\n",
            "        case Outer.Empty:\n",
            "            print(0)\n",
            "    var h = Held.Full(Point { x: 3, y: 4 }, \"pt\")\n",
            "    match h:\n",
            "        case Held.Full(p, label):\n",
            "            print(p.x + p.y)\n",
            "            print(label)\n",
            "        case Held.Blank:\n",
            "            print(0)\n",
            "    print(live_allocations() - base)\n",
        ),
        "42\n7\npt\n0\n",
    );
}

#[test]
fn returns_with_ensures_and_definite_return() {
    // Every arm returns, so there is no trailing return; the
    // postcondition runs on each arm's normal return.
    assert_stdout(
        "returns-ensures",
        &[
            SHAPE_PRELUDE,
            "fn area(s: Shape) -> float:\n",
            "    ensures result >= 0.0\n",
            "    match s:\n",
            "        case Shape.Rect(w, h):\n",
            "            return w * h\n",
            "        case Shape.Circle(r):\n",
            "            return 3.14 * r * r\n",
            "        case Shape.Empty:\n",
            "            return 0.0\n",
            "fn main():\n",
            "    print(area(Shape.Rect(2.0, 3.0)))\n",
            "    print(area(Shape.Empty))\n",
            "    print(area(Shape.Circle(1.0)))\n",
            "    print(live_allocations())\n",
        ]
        .concat(),
        "6\n0\n3.14\n0\n",
    );
}

#[test]
fn loop_cleanup_break_and_continue() {
    // Bindings drop on every normal exit: fallthrough, `break` from
    // an arm, and each loop iteration.
    assert_stdout(
        "loop-cleanup",
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var i = 0\n",
            "    var total = 0\n",
            "    while i < 5:\n",
            "        var m = Message.Text(\"ab\")\n",
            "        if i == 3:\n",
            "            m = Message.Empty\n",
            "        match m:\n",
            "            case Message.Pair(a, b):\n",
            "                total += a + b\n",
            "            case Message.Text(t):\n",
            "                total += string_len(t)\n",
            "            case Message.Empty:\n",
            "                print(\"stop\")\n",
            "                break\n",
            "        i += 1\n",
            "    print(total)\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat(),
        "stop\n6\n0\n",
    );
}

#[test]
fn unit_parentheses_sparse_tags_and_arm_scope() {
    // `Color.Red()` and `Color.Blue` spell the same unit arm;
    // dispatch uses actual discriminants (2 and the implicit 3);
    // an arm binding shadows the outer `v` only inside its arm.
    assert_stdout(
        "unit-parens-sparse-scope",
        concat!(
            "enum Status:\n",
            "    Pending = 0\n",
            "    Active = 2\n",
            "    Done\n",
            "enum Color:\n",
            "    Red\n",
            "    Green\n",
            "    Blue\n",
            "enum Num:\n",
            "    Val(int)\n",
            "    Word(string)\n",
            "    Zero\n",
            "fn main():\n",
            "    var v = 100\n",
            "    var s = Status.Done\n",
            "    match s:\n",
            "        case Status.Pending:\n",
            "            print(0)\n",
            "        case Status.Active:\n",
            "            print(2)\n",
            "        case Status.Done:\n",
            "            print(3)\n",
            "    var c = Color.Red\n",
            "    match c:\n",
            "        case Color.Red():\n",
            "            print(1)\n",
            "        case Color.Green():\n",
            "            print(2)\n",
            "        case Color.Blue:\n",
            "            print(3)\n",
            "    var n = Num.Val(7)\n",
            "    match n:\n",
            "        case Num.Val(v):\n",
            "            if true:\n",
            "                let v = 99\n",
            "                print(v)\n",
            "            print(v)\n",
            "        case Num.Word(w):\n",
            "            print(w)\n",
            "        case Num.Zero:\n",
            "            print(0)\n",
            "    print(v)\n",
            "    var m = Num.Zero\n",
            "    match m:\n",
            "        case Num.Val(v):\n",
            "            print(v)\n",
            "        case Num.Word(w):\n",
            "            print(w)\n",
            "        case Num.Zero:\n",
            "            print(0)\n",
            "    print(live_allocations())\n",
        ),
        "3\n1\n99\n7\n100\n0\n2\n",
    );
}

#[test]
fn moved_var_reinitialises_and_binding_transfers() {
    // A `var` scrutinee moves, then reinitialises and matches again;
    // a string binding moves onward into a `take` call and drops
    // exactly once there.
    assert_stdout(
        "move-reassign-transfer",
        &[
            MESSAGE_PRELUDE,
            "fn eat(take s: string):\n",
            "    print(s)\n",
            "fn untext(take m: Message) -> string:\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            return t\n",
            "        case Message.Pair(a, b):\n",
            "            return \"pair\"\n",
            "        case Message.Empty:\n",
            "            return \"empty\"\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var m = Message.Text(\"one\")\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            eat(move t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    m = Message.Pair(1, 2)\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    var m2 = Message.Text(\"two\")\n",
            "    print(untext(move m2))\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat(),
        "one\n3\ntwo\n0\n",
    );
}

#[test]
fn clone_of_borrowed_parameter_matches() {
    // The documented correction for a borrowed non-Copy parameter:
    // match an explicit `clone(...)` temporary.
    assert_stdout(
        "clone-borrowed",
        &[
            MESSAGE_PRELUDE,
            "fn show_read(m: Message):\n",
            "    match clone(m):\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var m = Message.Text(\"kept\")\n",
            "    show_read(m)\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat(),
        "kept\nkept\n0\n",
    );
}

#[test]
fn underscore_binding_copy_field_and_continue() {
    // `_` binds an ordinary (here unused) name; a Copy enum field
    // scrutinee copies out of the holder, which stays usable.
    assert_stdout(
        "underscore-and-copy-field",
        &[
            MESSAGE_PRELUDE,
            "enum Color:\n",
            "    Red\n",
            "    Green\n",
            "    Blue\n",
            "struct Holder:\n",
            "    color: Color\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var m = Message.Pair(10, 20)\n",
            "    match m:\n",
            "        case Message.Pair(_, b):\n",
            "            print(b)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    var h = Holder { color: Color.Blue }\n",
            "    match h.color:\n",
            "        case Color.Red:\n",
            "            print(1)\n",
            "        case Color.Green:\n",
            "            print(2)\n",
            "        case Color.Blue:\n",
            "            print(3)\n",
            "    match h.color:\n",
            "        case Color.Red:\n",
            "            print(1)\n",
            "        case Color.Green:\n",
            "            print(2)\n",
            "        case Color.Blue:\n",
            "            print(3)\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat(),
        "20\n3\n3\n2\n",
    );
    // `continue` from inside an arm drops the bindings and reaches
    // the loop back edge; an early return drops its arm bindings.
    assert_stdout(
        "continue-and-return-cleanup",
        &[
            MESSAGE_PRELUDE,
            "fn shout(take m: Message) -> int:\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "            return 1\n",
            "        case Message.Pair(a, b):\n",
            "            return a + b\n",
            "        case Message.Empty:\n",
            "            return 0\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var i = 0\n",
            "    var total = 0\n",
            "    while i < 4:\n",
            "        var m = Message.Pair(i, 1)\n",
            "        match m:\n",
            "            case Message.Pair(a, b):\n",
            "                total += a\n",
            "                if a == 1:\n",
            "                    i += 1\n",
            "                    continue\n",
            "            case Message.Text(t):\n",
            "                print(t)\n",
            "            case Message.Empty:\n",
            "                print(0)\n",
            "        i += 1\n",
            "    print(total)\n",
            "    var s = Message.Text(\"early\")\n",
            "    print(shout(move s))\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat(),
        "6\nearly\n1\n0\n",
    );
}

#[test]
fn complete_different_variants_after_if_else_match() {
    // F1 positive control: both branches assign a complete value of
    // a different variant; the join is unknown-variant but complete
    // on every path, so matching afterwards is accepted on both
    // backends with a zero leak delta.
    for (label, flag, expected) in [
        ("join-pair-branch", "true", "7\n0\n"),
        ("join-text-branch", "false", "hello\n0\n"),
    ] {
        let source = [
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    let base = live_allocations()\n",
            &format!("    let flag = {flag}\n"),
            "    var m: Message\n",
            "    if flag:\n",
            "        m = Message.Pair(3, 4)\n",
            "    else:\n",
            "        m = Message.Text(\"hello\")\n",
            "    match m:\n",
            "        case Message.Pair(a, b):\n",
            "            print(a + b)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    print(live_allocations() - base)\n",
        ]
        .concat();
        assert_stdout(label, &source, expected);
    }
}

#[test]
fn exhaustive_match_negatives_are_e2022() {
    // Missing variant.
    assert_code_and_message(
        &[
            SHAPE_PRELUDE,
            "fn main():\n",
            "    var s = Shape.Empty\n",
            "    match s:\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w)\n",
        ]
        .concat(),
        "missing-variant",
        "E2022",
        "non-exhaustive match on enum `Shape`: missing variant `Empty`",
    );
    // Repeated variant (which also leaves Empty missing).
    let repeated = &[
        SHAPE_PRELUDE,
        "fn main():\n",
        "    var s = Shape.Empty\n",
        "    match s:\n",
        "        case Shape.Circle(r):\n",
        "            print(r)\n",
        "        case Shape.Rect(w, h):\n",
        "            print(w)\n",
        "        case Shape.Rect(w, h):\n",
        "            print(h)\n",
    ]
    .concat();
    assert_message_contains(
        repeated,
        "repeated-variant",
        "E2022",
        "duplicate variant `Rect` in match on enum `Shape`",
    );
    assert_message_contains(
        repeated,
        "repeated-variant-missing",
        "E2022",
        "missing variant `Empty`",
    );
    // Unknown variant under the right enum.
    assert_message_contains(
        &[
            SHAPE_PRELUDE,
            "fn main():\n",
            "    var s = Shape.Empty\n",
            "    match s:\n",
            "        case Shape.Square(x):\n",
            "            print(x)\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w)\n",
            "        case Shape.Empty:\n",
            "            print(0.0)\n",
        ]
        .concat(),
        "unknown-variant",
        "E2022",
        "enum `Shape` has no variant `Square`",
    );
    // Right variant name under the wrong enum.
    assert_code_and_message(
        &[
            SHAPE_PRELUDE,
            "fn main():\n",
            "    var s = Shape.Empty\n",
            "    match s:\n",
            "        case Color.Red:\n",
            "            print(1)\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w)\n",
            "        case Shape.Empty:\n",
            "            print(0.0)\n",
        ]
        .concat(),
        "wrong-enum",
        "E2022",
        "match on `Shape` cannot use variant `Red` of enum `Color`",
    );
    // A struct name is not an enum qualifier.
    assert_message_contains(
        &[
            SHAPE_PRELUDE,
            "struct Point:\n",
            "    x: int\n",
            "fn main():\n",
            "    var s = Shape.Empty\n",
            "    match s:\n",
            "        case Point.X:\n",
            "            print(1)\n",
            "        case Shape.Circle(r):\n",
            "            print(r)\n",
            "        case Shape.Rect(w, h):\n",
            "            print(w)\n",
            "        case Shape.Empty:\n",
            "            print(0.0)\n",
        ]
        .concat(),
        "struct-qualifier",
        "E2022",
        "is not an enum type",
    );
}

#[test]
fn arity_and_non_enum_negatives() {
    // Too few bindings.
    assert_code_and_message(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Pair(a):\n",
            "            print(a)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "arity-too-few",
        "E2010",
        "variant `Pair` of enum `Message` expects 2 binding(s), found 1",
    );
    // A binding on a unit variant.
    assert_code_and_message(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty(x):\n",
            "            print(x)\n",
        ]
        .concat(),
        "arity-unit-binding",
        "E2010",
        "variant `Empty` of enum `Message` expects 0 binding(s), found 1",
    );
    // No parentheses on a payload variant binds nothing.
    assert_message_contains(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Text:\n",
            "            print(1)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "arity-no-parens",
        "E2010",
        "expects 1 binding(s), found 0",
    );
    // Non-enum scrutinees.
    assert_code_and_message(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    match 42:\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "non-enum-literal",
        "E2005",
        "`match` requires an enum value, found `int`",
    );
    assert_message_contains(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var n = 3\n",
            "    match n:\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "non-enum-local",
        "E2005",
        "`match` requires an enum value, found `int`",
    );
}

#[test]
fn binding_scope_and_duplicate_negatives() {
    // Duplicate binding inside one arm.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Pair(a, a):\n",
            "            print(a)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "duplicate-binding",
        &["E2003"],
    );
    // `_` has no special meaning: two `_` bindings still collide.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Pair(_, _):\n",
            "            print(1)\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "duplicate-underscore-binding",
        &["E2003"],
    );
    // A body binding reusing the arm binding's name is the usual
    // same-scope duplicate.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            let t = \"again\"\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "binding-redeclared-in-arm",
        &["E2003"],
    );
    // Bindings do not escape their arm.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    print(t)\n",
        ]
        .concat(),
        "binding-out-of-scope",
        &["E2002"],
    );
    // Bindings are immutable.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            t = \"again\"\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "binding-assignment",
        &["E2004"],
    );
}

#[test]
fn consumption_negatives_are_e2001() {
    // A borrowed read parameter cannot be consumed by matching a
    // non-Copy enum.
    assert_message_contains(
        &[
            MESSAGE_PRELUDE,
            "fn show(m: Message):\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    show(m)\n",
        ]
        .concat(),
        "borrowed-read-param",
        "E2001",
        "cannot consume borrowed parameter `m` in `match`",
    );
    // A `mut` parameter is borrowed too: matching it would steal the
    // caller's value even though the slot stays live.
    assert_message_contains(
        &[
            MESSAGE_PRELUDE,
            "fn show(mut m: Message) -> int:\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    return 1\n",
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    print(show(mut m))\n",
        ]
        .concat(),
        "borrowed-mut-param",
        "E2001",
        "cannot consume borrowed parameter `m` in `match`",
    );
    // Matching a field is a partial move.
    assert_message_contains(
        &[
            MESSAGE_PRELUDE,
            "struct Holder:\n",
            "    msg: Message\n",
            "fn main():\n",
            "    var h = Holder { msg: Message.Empty }\n",
            "    match h.msg:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "partial-move-field",
        "E2001",
        "partially moved",
    );
    // The scrutinee binding itself is moved: reuse is E2001.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn eat(take m: Message) -> int:\n",
            "    return 1\n",
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            print(t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
            "    print(eat(move m))\n",
        ]
        .concat(),
        "scrutinee-reuse",
        &["E2001"],
    );
    // A moved binding cannot be reused inside its own arm either.
    assert_codes(
        &[
            MESSAGE_PRELUDE,
            "fn eat(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var m = Message.Empty\n",
            "    match m:\n",
            "        case Message.Text(t):\n",
            "            eat(move t)\n",
            "            eat(move t)\n",
            "        case Message.Pair(a, b):\n",
            "            print(a)\n",
            "        case Message.Empty:\n",
            "            print(0)\n",
        ]
        .concat(),
        "binding-reuse",
        &["E2001"],
    );
}

#[test]
fn rejected_match_produces_no_artifact() {
    let temp = TempDir::new("no-artifact-match");
    let source = [
        SHAPE_PRELUDE,
        "fn main():\n",
        "    var s = Shape.Empty\n",
        "    match s:\n",
        "        case Shape.Circle(r):\n",
        "            print(r)\n",
        "        case Shape.Rect(w, h):\n",
        "            print(w)\n",
    ]
    .concat();
    let path = temp.write("program.yom", &source);
    let executable: PathBuf = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors());
    assert!(outcome.artifact.is_none());
    assert!(!executable.exists(), "no artifact may be produced on error");
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2022".to_owned()]);
}
