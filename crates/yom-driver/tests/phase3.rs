//! Phase 3 parameter ownership mode tests (P3.01): read/`mut`/`take`
//! calls execute identically in the interpreter and native backends,
//! with caller-visible mutation, exactly-once transfer, and leak-free
//! normal exits. Negative cases assert stable user diagnostics through
//! the full pipeline and that no executable is produced for them.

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
        .join("parameters")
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
            "yom-phase3-{label}-{}-{counter}",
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
    let id = sources.add_file("phase3.yom", source);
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

fn codes_from_check(source: &str, label: &str) -> (Vec<String>, bool) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    (codes, outcome.internal)
}

fn assert_codes(source: &str, label: &str, expected: &[&str]) {
    let (codes, internal) = codes_from_check(source, label);
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}");
    assert!(!internal, "{label}: diagnostic must not be internal");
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

fn run_fixture() -> ExecutionResult {
    let source = fs::read_to_string(fixtures_dir().join("valid.yom")).expect("fixture readable");
    run_source("valid-fixture", &source)
}

#[test]
fn valid_fixture_read_mut_and_take_execute_on_both_backends() {
    let result = run_fixture();
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    // deposit(mut account, 50) on 100 -> 150; increment(mut n) on 2 -> 3;
    // baseline 1 (the account payload); read_twice prints Yom twice;
    // consume(move message) prints Yom and drops the take parameter,
    // restoring the baseline of 1.
    assert_eq!(result.stdout, "150\n3\n1\nYom\nYom\nYom\n1\n");
}

#[test]
fn mut_scalars_forward_and_copy_back_on_both_backends() {
    assert_stdout(
        "mut-forward",
        concat!(
            "fn increment(mut n: int):\n",
            "    n += 1\n",
            "fn outer(mut n: int):\n",
            "    increment(mut n)\n",
            "    increment(mut n)\n",
            "fn set_five(mut n: int):\n",
            "    n = 5\n",
            "fn main():\n",
            "    var n = 1\n",
            "    outer(mut n)\n",
            "    print(n)\n",
            "    set_five(mut n)\n",
            "    print(n)\n",
        ),
        "3\n5\n",
    );
}

#[test]
fn mut_handles_replace_without_leaking_on_both_backends() {
    assert_stdout(
        "mut-string-replace",
        concat!(
            "fn replace(mut s: string):\n",
            "    s = \"new\"\n",
            "fn grow(mut s: string):\n",
            "    s = s + \"!\"\n",
            "fn main():\n",
            "    var s = \"old\"\n",
            "    replace(mut s)\n",
            "    print(s)\n",
            "    grow(mut s)\n",
            "    print(s)\n",
            "    print(live_allocations())\n",
        ),
        "new\nnew!\n1\n",
    );
}

#[test]
fn mut_struct_and_method_parameters_are_caller_visible() {
    assert_stdout(
        "mut-struct",
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    fn deposit(mut self, mut amount: int):\n",
            "        amount += 1\n",
            "        self.balance += amount\n",
            "fn add_fee(mut account: Account):\n",
            "    account.balance -= 5\n",
            "fn main():\n",
            "    var account = Account { balance: 100 }\n",
            "    var amount = 49\n",
            "    account.deposit(mut amount)\n",
            "    print(account.balance)\n",
            "    print(amount)\n",
            "    add_fee(mut account)\n",
            "    print(account.balance)\n",
        ),
        "150\n50\n145\n",
    );
}

#[test]
fn take_return_early_return_and_reinit_execute_on_both_backends() {
    assert_stdout(
        "take-return",
        concat!(
            "fn pass(take s: string) -> string:\n",
            "    return s\n",
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    let a = \"one\"\n",
            "    print(pass(move a))\n",
            "    var b = \"two\"\n",
            "    consume(move b)\n",
            "    b = \"three\"\n",
            "    print(b)\n",
            "    print(live_allocations())\n",
        ),
        "one\ntwo\nthree\n1\n",
    );
    // Early return drops the take parameter exactly once on that path.
    assert_stdout(
        "take-early-return",
        concat!(
            "fn classify(take s: string, early: bool) -> int:\n",
            "    if early:\n",
            "        return 1\n",
            "    print(s)\n",
            "    return 2\n",
            "fn main():\n",
            "    let baseline = live_allocations()\n",
            "    var a = \"x\"\n",
            "    print(classify(move a, true))\n",
            "    print(live_allocations() - baseline)\n",
            "    var b = \"y\"\n",
            "    print(classify(move b, false))\n",
            "    print(live_allocations() - baseline)\n",
        ),
        "1\n0\ny\n2\n0\n",
    );
}

#[test]
fn copy_move_invalidates_the_binding() {
    // Explicit `move` invalidates even a Copy binding (INV-MOVE-1/2).
    assert_codes(
        concat!(
            "fn take_int(take n: int) -> int:\n",
            "    return n\n",
            "fn main():\n",
            "    var n = 1\n",
            "    print(take_int(move n))\n",
            "    print(n)\n",
        ),
        "copy-move-use-after",
        &["E2001"],
    );
    let (codes, internal) = codes_from_check(
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var s = \"x\"\n",
            "    consume(move s)\n",
            "    print(s)\n",
        ),
        "move-use-after",
    );
    assert!(codes.contains(&"E2001".to_owned()), "{codes:?}");
    assert!(!internal);
}

#[test]
fn branch_and_loop_use_after_move_are_rejected() {
    assert_codes(
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var s = \"x\"\n",
            "    var flag = true\n",
            "    if flag:\n",
            "        consume(move s)\n",
            "    else:\n",
            "        print(\"no\")\n",
            "    print(s)\n",
        ),
        "branch-use-after-move",
        &["E2001"],
    );
    assert_codes(
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var s = \"x\"\n",
            "    var i = 0\n",
            "    while i < 2:\n",
            "        consume(move s)\n",
            "        i += 1\n",
        ),
        "loop-use-after-move",
        &["E2001"],
    );
}

#[test]
fn old_ensures_observe_mut_parameters_on_both_backends() {
    assert_stdout(
        "old-mut",
        concat!(
            "fn bump(mut n: int):\n",
            "    ensures n == old(n) + 1\n",
            "    n += 1\n",
            "fn main():\n",
            "    var n = 41\n",
            "    bump(mut n)\n",
            "    print(n)\n",
        ),
        "42\n",
    );
}

#[test]
fn invalid_calls_produce_no_artifact() {
    let temp = TempDir::new("no-artifact");
    let path = temp.write(
        "program.yom",
        concat!(
            "fn increment(mut n: int):\n",
            "    n += 1\n",
            "fn main():\n",
            "    var n = 1\n",
            "    increment(n)\n",
        ),
    );
    let executable: PathBuf = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(
        outcome.has_errors(),
        "missing mut modifier must fail the build"
    );
    assert!(outcome.artifact.is_none());
    assert!(!executable.exists(), "no artifact may be produced on error");
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(codes, vec!["E2010".to_owned()]);
}

#[test]
fn more_mut_and_take_shapes_execute_on_both_backends() {
    // Bool and float scalars copy back through the slot pointer too.
    assert_stdout(
        "mut-bool-float",
        concat!(
            "fn flip(mut b: bool):\n",
            "    b = not b\n",
            "fn scale(mut x: float):\n",
            "    x = x * 2.0\n",
            "fn main():\n",
            "    var b = true\n",
            "    flip(mut b)\n",
            "    print(b)\n",
            "    var x = 1.5\n",
            "    scale(mut x)\n",
            "    print(x)\n",
        ),
        "false\n3\n",
    );
    // Array elements and buffer contents mutate through a `mut`
    // parameter; a `take` buffer may be pushed to and returned.
    assert_stdout(
        "mut-array-buffer",
        concat!(
            "fn set_first(mut xs: [int; 2]):\n",
            "    xs[0] = 9\n",
            "fn push(mut b: buffer):\n",
            "    buffer_push(b, 65)\n",
            "fn push_take(take b: buffer) -> buffer:\n",
            "    buffer_push(b, 66)\n",
            "    return b\n",
            "fn main():\n",
            "    var xs = [1, 2]\n",
            "    set_first(mut xs)\n",
            "    print(xs[0])\n",
            "    var b = buffer_new()\n",
            "    push(mut b)\n",
            "    print(buffer_len(b))\n",
            "    var c = push_take(move b)\n",
            "    print(buffer_len(c))\n",
            "    print(buffer_get(c, 1))\n",
        ),
        "9\n1\n2\n66\n",
    );
    // Recursive forwarding and early-return copy-back.
    assert_stdout(
        "mut-recursive-early",
        concat!(
            "fn count(mut n: int, steps: int):\n",
            "    if steps == 0:\n",
            "        return\n",
            "    n += steps\n",
            "    count(mut n, steps - 1)\n",
            "fn maybe(mut n: int, early: bool):\n",
            "    if early:\n",
            "        n = 99\n",
            "        return\n",
            "    n = 0\n",
            "fn main():\n",
            "    var n = 0\n",
            "    count(mut n, 3)\n",
            "    print(n)\n",
            "    maybe(mut n, true)\n",
            "    print(n)\n",
            "    maybe(mut n, false)\n",
            "    print(n)\n",
        ),
        "6\n99\n0\n",
    );
    // Storing a take parameter into an aggregate transfers it once.
    assert_stdout(
        "take-store",
        concat!(
            "struct Holder:\n",
            "    s: string\n",
            "fn wrap(take s: string) -> Holder:\n",
            "    return Holder { s: s }\n",
            "fn main():\n",
            "    let s = \"boxed\"\n",
            "    let h = wrap(move s)\n",
            "    print(h.s)\n",
            "    print(live_allocations())\n",
        ),
        "boxed\n2\n",
    );
    // Reassigning a Copy struct through `mut`, and calling a checked
    // `mut self` method on a `mut` parameter.
    assert_stdout(
        "mut-copy-replace",
        concat!(
            "struct Point:\n",
            "    x: int\n",
            "    fn shift(mut self, by: int):\n",
            "        self.x += by\n",
            "fn replace(mut p: Point):\n",
            "    p = Point { x: 7 }\n",
            "fn go(mut p: Point):\n",
            "    p.shift(3)\n",
            "fn main():\n",
            "    var p = Point { x: 1 }\n",
            "    replace(mut p)\n",
            "    print(p.x)\n",
            "    go(mut p)\n",
            "    print(p.x)\n",
            "    print(live_allocations())\n",
        ),
        "7\n10\n1\n",
    );
    // A void take parameter is readable in ensures before it drops.
    assert_stdout(
        "take-ensures",
        concat!(
            "fn consume(take s: string):\n",
            "    ensures s == \"Yom\"\n",
            "    print(s)\n",
            "fn main():\n",
            "    let s = \"Yom\"\n",
            "    consume(move s)\n",
            "    print(live_allocations())\n",
        ),
        "Yom\n0\n",
    );
}

#[test]
fn completed_scalar_reads_snapshot_before_later_effects() {
    // pair(n, bump(mut n)) must capture n == 1 before the nested call.
    assert_stdout(
        "snapshot-call-args",
        concat!(
            "fn bump(mut n: int) -> int:\n",
            "    n += 1\n",
            "    return n\n",
            "fn pair(a: int, b: int):\n",
            "    print(a)\n",
            "    print(b)\n",
            "fn main():\n",
            "    var n = 1\n",
            "    pair(n, bump(mut n))\n",
            "    print(n)\n",
        ),
        "1\n2\n2\n",
    );
    // Binary operands snapshot left-to-right as well.
    assert_stdout(
        "snapshot-binary",
        concat!(
            "fn bump(mut n: int) -> int:\n",
            "    n += 1\n",
            "    return n\n",
            "fn main():\n",
            "    var n = 1\n",
            "    print(n + bump(mut n))\n",
            "    print(n)\n",
            "    var m = 1\n",
            "    m += bump(mut m)\n",
            "    print(m)\n",
        ),
        "3\n2\n3\n",
    );
    // Index operands snapshot before later effects in the index expr.
    assert_stdout(
        "snapshot-index",
        concat!(
            "fn step(mut i: int) -> int:\n",
            "    i += 1\n",
            "    return i\n",
            "fn main():\n",
            "    var xs = [10, 20, 30]\n",
            "    var i = 0\n",
            "    print(xs[i + step(mut i)])\n",
            "    print(i)\n",
        ),
        "20\n1\n",
    );
}

#[test]
fn nested_conflicts_with_held_operands_are_e2021() {
    let prelude = concat!(
        "struct Outer:\n",
        "    n: int\n",
        "    fn read_m(self, other: int) -> int:\n",
        "        return self.n + other\n",
        "    fn mut_m(mut self, other: int) -> int:\n",
        "        self.n += other\n",
        "        return self.n\n",
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn replace(mut s: string):\n",
        "    s = \"new\"\n",
        "fn pair_i(mut a: int, b: int):\n",
        "    a += b\n",
        "fn pair_s(a: string, b: int):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn bump_o(mut o: Outer) -> int:\n",
        "    o.n += 1\n",
        "    return o.n\n",
        "fn consume_len(take s: string) -> int:\n",
        "    return string_len(s)\n",
    );
    for (label, body) in [
        (
            "nested-mut-mut",
            "    var n = 1\n    pair_i(mut n, bump(mut n))\n",
        ),
        (
            "nested-read-replace",
            "    var s = \"old\"\n    pair_s(s, replace_len(mut s))\n",
        ),
        (
            "nested-read-method",
            "    var o = Outer { n: 1 }\n    print(o.read_m(bump_o(mut o)))\n",
        ),
        (
            "nested-mut-method",
            "    var o = Outer { n: 1 }\n    print(o.mut_m(bump_o(mut o)))\n",
        ),
        (
            "nested-move",
            "    var s = \"old\"\n    pair_s(s, consume_len(move s))\n",
        ),
    ] {
        let source = format!(
            "{prelude}fn replace_len(mut s: string) -> int:\n    replace(mut s)\n    return string_len(s)\nfn main():\n{body}"
        );
        assert_codes(&source, label, &["E2021"]);
    }
}

#[test]
fn receiver_forwarding_is_rejected_but_projected_mutation_works() {
    // Plain `mut self` forwarding enables replacement of the receiver.
    assert_codes(
        concat!(
            "struct Inner:\n",
            "    n: int\n",
            "    fn reset_via(mut self):\n",
            "        reset(mut self)\n",
            "fn reset(mut x: Inner):\n",
            "    x = Inner { n: 0 }\n",
            "fn main():\n",
            "    var i = Inner { n: 1 }\n",
            "    i.reset_via()\n",
        ),
        "receiver-forward-plain",
        &["E2004"],
    );
    // Projected forwarding is not a named binding either.
    assert_codes(
        concat!(
            "struct Inner:\n",
            "    n: int\n",
            "struct Outer:\n",
            "    inner: Inner\n",
            "    fn reset_it(mut self):\n",
            "        reset(mut self.inner)\n",
            "fn reset(mut x: Inner):\n",
            "    x = Inner { n: 0 }\n",
            "fn main():\n",
            "    var o = Outer { inner: Inner { n: 1 } }\n",
            "    o.reset_it()\n",
        ),
        "receiver-forward-projected",
        &["E2010"],
    );
    // Legitimate mutating receiver calls on a field still work, with
    // balanced allocations (the run harness leak-checks on exit).
    assert_stdout(
        "projected-receiver-ok",
        concat!(
            "struct Inner:\n",
            "    n: int\n",
            "    invariant self.n >= 0\n",
            "    fn bump(mut self):\n",
            "        self.n += 5\n",
            "struct Outer:\n",
            "    inner: Inner\n",
            "    fn go(mut self):\n",
            "        self.inner.bump()\n",
            "fn main():\n",
            "    var o = Outer { inner: Inner { n: 1 } }\n",
            "    o.go()\n",
            "    print(o.inner.n)\n",
            "    print(live_allocations())\n",
        ),
        "6\n2\n",
    );
    // Plain var replacement through an ordinary `mut` parameter works.
    assert_stdout(
        "plain-var-replacement",
        concat!(
            "struct Inner:\n",
            "    n: int\n",
            "fn reset(mut x: Inner):\n",
            "    x = Inner { n: 42 }\n",
            "fn main():\n",
            "    var i = Inner { n: 1 }\n",
            "    reset(mut i)\n",
            "    print(i.n)\n",
        ),
        "42\n",
    );
}

#[test]
fn take_methods_forwarding_ensures_and_copy_aggregates() {
    assert_stdout(
        "take-method-forward",
        concat!(
            "struct Sink:\n",
            "    fn take_it(self, take s: string):\n",
            "        print(s)\n",
            "fn forward(take s: string):\n",
            "    consume2(move s)\n",
            "fn consume2(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    let sink = Sink {}\n",
            "    let a = \"method\"\n",
            "    sink.take_it(move a)\n",
            "    let b = \"forwarded\"\n",
            "    forward(move b)\n",
        ),
        "method\nforwarded\n",
    );
    // Non-void ensures over the returned literal is fine...
    assert_stdout(
        "take-ensures-pass",
        concat!(
            "fn pass(take s: string) -> string:\n",
            "    ensures result == \"Yom\"\n",
            "    return s\n",
            "fn main():\n",
            "    let s = \"Yom\"\n",
            "    print(pass(move s))\n",
        ),
        "Yom\n",
    );
    // ...but ensures may not read the take parameter after it was
    // moved into the result (use-after-move at the exit check).
    assert_codes(
        concat!(
            "fn pass(take s: string) -> string:\n",
            "    ensures result == s\n",
            "    return s\n",
            "fn main():\n",
            "    let s = \"Yom\"\n",
            "    print(pass(move s))\n",
        ),
        "take-ensures-moved-read",
        &["E2001"],
    );
    // Copy aggregate: explicit move invalidates; reinit revives.
    assert_stdout(
        "copy-aggregate-reinit",
        concat!(
            "struct Point:\n",
            "    x: int\n",
            "fn take_point(take p: Point) -> Point:\n",
            "    return p\n",
            "fn main():\n",
            "    var p = Point { x: 1 }\n",
            "    print(take_point(move p).x)\n",
            "    p = Point { x: 2 }\n",
            "    print(p.x)\n",
        ),
        "1\n2\n",
    );
    assert_codes(
        concat!(
            "struct Point:\n",
            "    x: int\n",
            "fn take_point(take p: Point) -> Point:\n",
            "    return p\n",
            "fn main():\n",
            "    var p = Point { x: 1 }\n",
            "    print(take_point(move p).x)\n",
            "    print(p.x)\n",
        ),
        "copy-aggregate-use-after-move",
        &["E2001"],
    );
    // Branch-local consume drops the take parameter in the callee;
    // the allocation baseline is restored on both paths.
    assert_stdout(
        "branch-take-cleanup",
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    let baseline = live_allocations()\n",
            "    var s = \"x\"\n",
            "    var flag = true\n",
            "    if flag:\n",
            "        consume(move s)\n",
            "    else:\n",
            "        print(\"no\")\n",
            "    print(live_allocations() - baseline)\n",
        ),
        "x\n0\n",
    );
}

#[test]
fn take_parameter_can_move_into_a_var_local_for_mutation() {
    assert_stdout(
        "take-into-var",
        concat!(
            "fn mutate_take(take p: string):\n",
            "    var q = p\n",
            "    q = q + \"!\"\n",
            "    print(q)\n",
            "fn main():\n",
            "    let s = \"hi\"\n",
            "    mutate_take(move s)\n",
            "    print(live_allocations())\n",
        ),
        "hi!\n0\n",
    );
}

#[test]
fn wrapped_reads_against_explicit_modes_are_rejected() {
    let prelude = concat!(
        "fn pair(mut a: int, b: int):\n",
        "    a += b\n",
        "fn pair_read_first(a: int, mut b: int):\n",
        "    b += a\n",
        "fn pair_take(a: int, take b: int) -> int:\n",
        "    return a + b\n",
        "fn read_it(n: int) -> int:\n",
        "    return n\n",
        "fn bump(mut n: int) -> int:\n",
        "    n += 1\n",
        "    return n\n",
        "fn f(mut a: int, b: int):\n",
        "    a += b\n",
    );
    for (label, body) in [
        (
            "wrapped-mut-first",
            "    var x = 1\n    pair(mut x, x + 0)\n",
        ),
        (
            "wrapped-read-first",
            "    var x = 1\n    pair_read_first(x + 0, mut x)\n",
        ),
        (
            "wrapped-read-vs-move",
            "    var x = 1\n    print(pair_take(x + 0, move x))\n",
        ),
        (
            "wrapped-nested-read",
            "    var n = 1\n    f(mut n, read_it(n))\n",
        ),
    ] {
        assert_codes(&format!("{prelude}fn main():\n{body}"), label, &["E2021"]);
    }
    // Controls: the ADR-009 snapshot case and disjoint wrapped reads
    // remain legal and execute with pre-effect values.
    assert_stdout(
        "wrapped-controls",
        concat!(
            "fn pair(a: int, b: int):\n",
            "    print(a)\n",
            "    print(b)\n",
            "fn bump(mut n: int) -> int:\n",
            "    n += 1\n",
            "    return n\n",
            "fn main():\n",
            "    var n = 1\n",
            "    var m = 10\n",
            "    pair(n, bump(mut n))\n",
            "    pair(m + 0, bump(mut n))\n",
        ),
        "1\n2\n10\n3\n",
    );
}

#[test]
fn index_reads_and_buffer_push_target_snapshot_execute() {
    // buffer_push(buffers[i], bump_i(mut i)): the target place and
    // its index are evaluated (and the buffer handle loaded) before
    // the nested call mutates `i`, so the push lands in buffers[0]
    // and `i` ends at 1 on both backends.
    assert_stdout(
        "buffer-push-index-snapshot",
        concat!(
            "fn bump_i(mut i: int) -> u8:\n",
            "    i += 1\n",
            "    return 65\n",
            "fn main():\n",
            "    var buffers = [buffer_new(), buffer_new()]\n",
            "    var i = 0\n",
            "    buffer_push(buffers[i], bump_i(mut i))\n",
            "    print(buffer_len(buffers[0]))\n",
            "    print(buffer_len(buffers[1]))\n",
            "    print(i)\n",
        ),
        "1\n0\n1\n",
    );
    // Direct wrapped index read against a live `mut` operand: E2021
    // through the full pipeline, exactly one diagnostic.
    assert_codes(
        concat!(
            "fn f(mut idx: int, s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var a = [\"x\", \"y\"]\n",
            "    var i = 0\n",
            "    f(mut i, a[i])\n",
        ),
        "index-read-vs-mut",
        &["E2021"],
    );
}

#[test]
fn mutating_an_uninitialized_binding_is_e2015() {
    assert_codes(
        concat!(
            "fn touch(mut s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    var s: string\n",
            "    touch(mut s)\n",
        ),
        "mut-uninitialized",
        &["E2015"],
    );
}
