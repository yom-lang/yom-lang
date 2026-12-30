//! Phase 2 owned-memory, aggregate, invariant and instrumentation tests.
//!
//! Every executable case compares the reference interpreter with the native
//! Cranelift pipeline and asserts leak-free instrumentation on normal exits.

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
use yom_source::{SourceMap, SourceSpan};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("phase-2")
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
            "yom-phase2-{label}-{}-{counter}",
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
    let id = sources.add_file("phase2.yom", source);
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

fn assert_user_code(source: &str, label: &str, expected: &str) {
    let (codes, internal) = codes_from_check(source, label);
    assert!(
        codes.contains(&expected.to_owned()),
        "{label}: expected {expected} in {codes:?}"
    );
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

fn assert_trap(label: &str, source: &str, expected: TrapKind, expected_stdout: &str) -> SourceSpan {
    let (sources, verified) = verified_module(source);
    let interpreted = Interpreter::new().run_main(&verified);
    let path = TempDir::new(label);
    let source_path = path.write("program.yom", source);
    let executable = path.join(&executable_name("program-bin"));
    let outcome = build_file(&source_path, &executable);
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
    assert_eq!(
        interpreted.stdout, expected_stdout,
        "{label}: interpreter stdout"
    );
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, expected, "{label}: trap kind");
            let span = span.expect("trap span");
            let file = sources.file(span.file()).expect("span file");
            assert!(span.end() <= file.len());
            span
        }
        other => panic!("{label}: expected trap, got {other:?}"),
    }
}

fn assert_trap_line(label: &str, source: &str, expected_fragment: &str) {
    let path = TempDir::new(label);
    let source_path = path.write("program.yom", source);
    let executable = path.join(&executable_name("program-bin"));
    let outcome = build_file(&source_path, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    let native = Command::new(&executable).output().expect("binary runs");
    assert!(!native.status.success(), "{label}: native must abort");
    let stderr = String::from_utf8_lossy(&native.stderr);
    assert!(
        stderr.contains(expected_fragment),
        "{label}: expected {expected_fragment:?} in native stderr, got {stderr:?}"
    );
}

fn fixture_path(relative: &str) -> PathBuf {
    fixtures_dir().join(relative)
}

fn check_fixture_clean(relative: &str) {
    let outcome = check_file(&fixture_path(relative));
    assert!(
        !outcome.has_errors(),
        "{relative} should check cleanly: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{relative} must not be internal");
}

fn fixture_codes(relative: &str) -> Vec<String> {
    let outcome = check_file(&fixture_path(relative));
    assert!(!outcome.internal, "{relative} must be a user diagnostic");
    outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

#[test]
fn structs_methods_defaults_and_fields_execute() {
    assert_stdout(
        "structs",
        concat!(
            "struct Point:\n",
            "    x: int\n",
            "    y: int\n",
            "    fn sum(self) -> int:\n",
            "        return self.x + self.y\n",
            "    fn shift(mut self, dx: int, dy: int):\n",
            "        self.x += dx\n",
            "        self.y += dy\n",
            "\n",
            "fn main():\n",
            "    let p = Point { x: 1, y: 2 }\n",
            "    print(p.sum())\n",
            "    var q = Point { x: 3, y: 4 }\n",
            "    q.shift(10, 20)\n",
            "    print(q.x)\n",
            "    print(q.y)\n",
        ),
        "3\n13\n24\n",
    );
}

#[test]
fn struct_defaults_are_evaluated_per_construction() {
    assert_stdout(
        "defaults",
        concat!(
            "fn bump() -> int:\n",
            "    print(\"default\")\n",
            "    return 9\n",
            "\n",
            "struct Boxed:\n",
            "    value: int = bump()\n",
            "    label: string = \"box\"\n",
            "\n",
            "fn main():\n",
            "    let a = Boxed {}\n",
            "    let b = Boxed {}\n",
            "    print(a.value)\n",
            "    print(b.label)\n",
        ),
        "default\ndefault\n9\nbox\n",
    );
}

#[test]
fn owned_struct_moves_clone_and_drop_counts() {
    assert_stdout(
        "owned-struct",
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "    n: int\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let a = Holder { text: \"hi\", n: 1 }\n",
            "    print(live_allocations() - base)\n",
            "    let b = a\n",
            "    print(b.text)\n",
            "    let c = clone(b)\n",
            "    print(c.text)\n",
            "    print(c.n)\n",
            "    print(live_allocations() - base)\n",
            "    print(b.text)\n",
        ),
        "2\nhi\nhi\n1\n4\nhi\n",
    );
}

#[test]
fn copy_structs_and_copy_arrays_deep_copy() {
    assert_stdout(
        "copy-struct",
        concat!(
            "struct Vec2:\n",
            "    x: int\n",
            "    y: int\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let a = Vec2 { x: 1, y: 2 }\n",
            "    let b = a\n",
            "    var xs: [int; 3] = [1, 2, 3]\n",
            "    let ys = xs\n",
            "    xs[0] = 10\n",
            "    print(a.x + b.y)\n",
            "    print(ys[0])\n",
            "    print(live_allocations() - base)\n",
        ),
        "3\n1\n4\n",
    );
}

#[test]
fn arrays_bounds_and_owned_elements() {
    assert_stdout(
        "arrays",
        concat!(
            "fn main():\n",
            "    var xs: [int; 4] = [1, 2, 3, 4]\n",
            "    print(xs[0] + xs[3])\n",
            "    xs[1] = 20\n",
            "    print(xs[1])\n",
            "    let ys = [7; 3]\n",
            "    print(ys[2])\n",
            "    var names: [string; 2] = [\"a\", \"b\"]\n",
            "    print(names[0])\n",
            "    names[1] = \"c\"\n",
            "    print(names[1])\n",
        ),
        "5\n20\n7\na\nc\n",
    );
}

#[test]
fn buffers_grow_and_match_allocation_counters() {
    assert_stdout(
        "buffers",
        concat!(
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let b = buffer_new()\n",
            "    var i: u8 = 0\n",
            "    while i < 20:\n",
            "        buffer_push(b, i)\n",
            "        i += 1\n",
            "    print(buffer_len(b))\n",
            "    print(buffer_get(b, 0))\n",
            "    print(buffer_get(b, 19))\n",
            "    print(live_allocations() - base)\n",
        ),
        "20\n0\n19\n2\n",
    );
}

#[test]
fn owned_strings_concat_clone_len_and_utf8() {
    assert_stdout(
        "strings",
        concat!(
            "fn main():\n",
            "    let s = \"héllo\"\n",
            "    print(s)\n",
            "    print(string_len(s))\n",
            "    let t = s + \"!\"\n",
            "    print(t)\n",
            "    print(s == \"héllo\")\n",
            "    let u = clone(s)\n",
            "    print(u)\n",
        ),
        "héllo\n6\nhéllo!\ntrue\nhéllo\n",
    );
}

#[test]
fn struct_invariants_and_method_contracts_execute() {
    assert_stdout(
        "invariants",
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    invariant self.balance >= 0\n",
            "    fn deposit(mut self, amount: int):\n",
            "        requires amount > 0\n",
            "        self.balance += amount\n",
            "    fn withdraw(mut self, amount: int):\n",
            "        requires amount > 0\n",
            "        requires amount <= self.balance\n",
            "        self.balance -= amount\n",
            "\n",
            "fn main():\n",
            "    var a = Account { balance: 5 }\n",
            "    a.deposit(3)\n",
            "    a.withdraw(2)\n",
            "    print(a.balance)\n",
        ),
        "6\n",
    );
}

#[test]
fn construction_invariant_failure_traps() {
    let source = concat!(
        "struct Positive:\n",
        "    x: int\n",
        "    invariant self.x > 0\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    let p = Positive { x: -1 }\n",
        "    print(p.x)\n",
    );
    let span = assert_trap(
        "construct-invariant",
        source,
        TrapKind::InvariantFailed,
        "before\n",
    );
    let text = &source[span.start()..span.end()];
    assert!(text.starts_with("invariant self.x > 0"), "{text:?}");
}

#[test]
fn method_entry_invariant_precedes_preconditions() {
    let source = concat!(
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x > 0\n",
        "    fn requires_false(self):\n",
        "        requires false\n",
        "        print(\"body\")\n",
        "    fn poison(mut self):\n",
        "        self.x = -1\n",
        "        self.requires_false()\n",
        "\n",
        "fn main():\n",
        "    var g = Guard { x: 1 }\n",
        "    g.poison()\n",
    );
    assert_trap("entry-order", source, TrapKind::InvariantFailed, "");
}

#[test]
fn method_exit_ensures_precede_invariants() {
    let source = concat!(
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x > 0\n",
        "    fn broken(mut self) -> int:\n",
        "        ensures result == 99\n",
        "        self.x = -1\n",
        "        return 1\n",
        "\n",
        "fn main():\n",
        "    var g = Guard { x: 1 }\n",
        "    print(g.broken())\n",
    );
    assert_trap("exit-order", source, TrapKind::PostconditionFailed, "");
}

#[test]
fn function_parameter_invariants_trap_at_callee_entry() {
    // ADR-028: a mut method temporarily breaks its own invariant and
    // passes itself to a free function. The read parameter is an
    // invariant-bearing object boundary, so `inspect` traps before
    // executing or printing anything.
    let source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn adjust(mut self):\n",
        "        self.quantity = -5\n",
        "        inspect(self)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn inspect(item: Item):\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.adjust()\n",
    );
    let span = assert_trap(
        "param-read-invariant",
        source,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &source[span.start()..span.end()],
        "invariant self.quantity >= 0"
    );
    assert_trap_line(
        "param-read-invariant-line",
        source,
        "fatal error: invariant failed in function `inspect` at line 3, column 5",
    );

    // A valid argument satisfies the entry check and the body runs.
    assert_stdout(
        "param-read-invariant-valid",
        concat!(
            "struct Item:\n",
            "    quantity: int\n",
            "    invariant self.quantity >= 0\n",
            "\n",
            "fn inspect(item: Item):\n",
            "    print(item.quantity)\n",
            "\n",
            "fn main():\n",
            "    var item = Item { quantity: 10 }\n",
            "    inspect(item)\n",
        ),
        "10\n",
    );

    // Parameter invariants run before the callee's preconditions.
    let ordered = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn adjust(mut self):\n",
        "        self.quantity = -5\n",
        "        inspect(self)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn inspect(item: Item):\n",
        "    requires false\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.adjust()\n",
    );
    assert_trap(
        "param-invariant-before-requires",
        ordered,
        TrapKind::InvariantFailed,
        "",
    );

    // `mut` parameters are checked at entry too.
    let mut_source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn adjust(mut self):\n",
        "        self.quantity = -5\n",
        "        var copy = self\n",
        "        inspect_mut(mut copy)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn inspect_mut(mut item: Item):\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.adjust()\n",
    );
    assert_trap(
        "param-mut-invariant",
        mut_source,
        TrapKind::InvariantFailed,
        "",
    );

    // `take` parameters are checked at entry too.
    let take_source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn adjust(mut self):\n",
        "        self.quantity = -5\n",
        "        var copy = self\n",
        "        inspect_take(move copy)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn inspect_take(take item: Item):\n",
        "    print(item.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.adjust()\n",
    );
    assert_trap(
        "param-take-invariant",
        take_source,
        TrapKind::InvariantFailed,
        "",
    );

    // A method's non-receiver invariant-bearing parameter is checked
    // as well, after the receiver passes its own entry check.
    let method_source = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn break_and_merge(mut self):\n",
        "        self.quantity = -5\n",
        "        var other = Item { quantity: 1 }\n",
        "        other.merge(self)\n",
        "        self.quantity = 20\n",
        "\n",
        "    fn merge(mut self, other: Item):\n",
        "        print(other.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.break_and_merge()\n",
    );
    let method_span = assert_trap(
        "param-method-extra-invariant",
        method_source,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &method_source[method_span.start()..method_span.end()],
        "invariant self.quantity >= 0"
    );
    assert_trap_line(
        "param-method-extra-invariant-line",
        method_source,
        "fatal error: invariant failed in function `Item.merge` at line 3, column 5",
    );

    // Resource parameters use the same checked boundary; a hook's own
    // receiver remains excluded (P3.17), but an ordinary function that
    // receives a torn-down resource traps at entry.
    let resource_source = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "    invariant self.id > 0\n",
        "\n",
        "    fn break_and_audit(mut self):\n",
        "        self.id = 0\n",
        "        audit(self)\n",
        "        self.id = 1\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn audit(ticket: Ticket):\n",
        "    print(ticket.id)\n",
        "\n",
        "fn main():\n",
        "    var ticket = Ticket { id: 5 }\n",
        "    ticket.break_and_audit()\n",
    );
    assert_trap(
        "param-resource-invariant",
        resource_source,
        TrapKind::InvariantFailed,
        "",
    );
}

#[test]
fn aggregate_and_exit_invariant_boundaries_trap() {
    // A Wrapper parameter carries an Item nested in a by-value field; the
    // callee entry check traverses the field and traps before printing.
    let nested = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self):\n",
        "        self.quantity = -5\n",
        "        var copy = self\n",
        "        var outer = Outer { inner: copy }\n",
        "        observe_outer(outer)\n",
        "        self.quantity = 20\n",
        "\n",
        "struct Outer:\n",
        "    inner: Item\n",
        "\n",
        "fn observe_outer(outer: Outer):\n",
        "    print(outer.inner.quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.leak()\n",
    );
    let span = assert_trap(
        "param-nested-struct-invariant",
        nested,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &nested[span.start()..span.end()],
        "invariant self.quantity >= 0"
    );
    assert_trap_line(
        "param-nested-struct-invariant-line",
        nested,
        "fatal error: invariant failed in function `observe_outer` at line 3, column 5",
    );

    // A fixed-array parameter loops over its elements at entry; the
    // invalid element sits after a valid one to pin the loop progression.
    let array = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self):\n",
        "        self.quantity = -5\n",
        "        var items: [Item; 2] = [Item { quantity: 1 }, Item { quantity: 2 }]\n",
        "        items[1] = self\n",
        "        observe_array(items)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn observe_array(items: [Item; 2]):\n",
        "    print(items[0].quantity + items[1].quantity)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.leak()\n",
    );
    let span = assert_trap(
        "param-array-invariant",
        array,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &array[span.start()..span.end()],
        "invariant self.quantity >= 0"
    );
    assert_trap_line(
        "param-array-invariant-line",
        array,
        "fatal error: invariant failed in function `observe_array` at line 3, column 5",
    );

    // Enum payload stores check invariant-bearing payloads so an invalid
    // Item cannot enter `Option[Item]` in the first place.
    let option = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self):\n",
        "        self.quantity = -5\n",
        "        let o = Option.Some(self)\n",
        "        observe_option(o)\n",
        "        self.quantity = 20\n",
        "\n",
        "fn observe_option(o: Option[Item]):\n",
        "    match o:\n",
        "        case Option.Some(item):\n",
        "            print(item.quantity)\n",
        "        case Option.None:\n",
        "            print(-999)\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    item.leak()\n",
    );
    let span = assert_trap(
        "param-enum-payload-invariant",
        option,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &option[span.start()..span.end()],
        "invariant self.quantity >= 0"
    );

    // A `mut` parameter replaced with the temporarily invalid receiver is
    // rechecked on normal exit before copy-out.
    let mut_param = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn swap(mut self, mut other: Item):\n",
        "        self.quantity = -5\n",
        "        other = self\n",
        "        self.quantity = 20\n",
        "\n",
        "fn main():\n",
        "    var a = Item { quantity: 10 }\n",
        "    var b = Item { quantity: 3 }\n",
        "    a.swap(mut b)\n",
        "    print(b.quantity)\n",
    );
    assert_trap(
        "param-mut-exit-invariant",
        mut_param,
        TrapKind::InvariantFailed,
        "",
    );

    // A Result payload is checked at EnumLit construction too.
    let result = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self) -> Result[Item, int]:\n",
        "        self.quantity = -5\n",
        "        let wrapped: Result[Item, int] = Result.Ok(self)\n",
        "        self.quantity = 20\n",
        "        return wrapped\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    match item.leak():\n",
        "        case Result.Ok(value):\n",
        "            print(value.quantity)\n",
        "        case Result.Err(code):\n",
        "            print(code)\n",
    );
    assert_trap(
        "param-result-payload-invariant",
        result,
        TrapKind::InvariantFailed,
        "",
    );

    // A method returning a direct copy of the temporarily invalid receiver is
    // caught by the exit return-value check.
    let return_copy = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self) -> Item:\n",
        "        self.quantity = -5\n",
        "        let copy = self\n",
        "        self.quantity = 20\n",
        "        return copy\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    let copy = item.leak()\n",
        "    print(copy.quantity)\n",
    );
    let span = assert_trap(
        "param-return-copy-invariant",
        return_copy,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &return_copy[span.start()..span.end()],
        "invariant self.quantity >= 0"
    );

    // A method returning a copy of the temporarily invalid receiver inside
    // an aggregate is caught by the exit return-value check.
    let return_wrapper = concat!(
        "struct Item:\n",
        "    quantity: int\n",
        "    invariant self.quantity >= 0\n",
        "\n",
        "    fn leak(mut self) -> Wrapper:\n",
        "        self.quantity = -5\n",
        "        let w = Wrapper { item: self }\n",
        "        self.quantity = 20\n",
        "        return w\n",
        "\n",
        "struct Wrapper:\n",
        "    item: Item\n",
        "\n",
        "fn main():\n",
        "    var item = Item { quantity: 10 }\n",
        "    let w = item.leak()\n",
        "    print(w.item.quantity)\n",
    );
    assert_trap(
        "param-return-wrapper-invariant",
        return_wrapper,
        TrapKind::InvariantFailed,
        "",
    );

    // Valid nested, array, mutable-array and method-return values pass
    // the entry/exit checks unchanged.
    assert_stdout(
        "param-aggregate-valid",
        concat!(
            "struct Item:\n",
            "    quantity: int\n",
            "    invariant self.quantity >= 0\n",
            "\n",
            "    fn bump(mut self) -> Outer:\n",
            "        self.quantity += 1\n",
            "        let outer = Outer { inner: self }\n",
            "        return outer\n",
            "\n",
            "struct Outer:\n",
            "    inner: Item\n",
            "\n",
            "fn observe_outer(outer: Outer) -> int:\n",
            "    return outer.inner.quantity\n",
            "\n",
            "fn observe_array(items: [Item; 2]) -> int:\n",
            "    return items[0].quantity + items[1].quantity\n",
            "\n",
            "fn observe_mut(mut items: [Item; 2]) -> int:\n",
            "    return items[0].quantity + items[1].quantity\n",
            "\n",
            "fn main():\n",
            "    var item = Item { quantity: 7 }\n",
            "    let outer = item.bump()\n",
            "    print(observe_outer(outer))\n",
            "    var items: [Item; 2] = [Item { quantity: 3 }, Item { quantity: 4 }]\n",
            "    print(observe_array(items))\n",
            "    print(observe_mut(mut items))\n",
        ),
        "8\n7\n7\n",
    );

    // Valid Option payloads pass the EnumLit store guard.
    assert_stdout(
        "param-option-valid",
        concat!(
            "struct Item:\n",
            "    quantity: int\n",
            "    invariant self.quantity >= 0\n",
            "\n",
            "fn observe(o: Option[Item]) -> int:\n",
            "    match o:\n",
            "        case Option.Some(item):\n",
            "            return item.quantity\n",
            "        case Option.None:\n",
            "            return 0\n",
            "\n",
            "fn main():\n",
            "    let item = Item { quantity: 9 }\n",
            "    let o = Option.Some(item)\n",
            "    print(observe(o))\n",
        ),
        "9\n",
    );

    // A valid invariant-bearing Err payload propagated with `?` passes
    // the error-payload store guard.
    assert_stdout(
        "param-propagation-error-payload-valid",
        concat!(
            "struct Item:\n",
            "    quantity: int\n",
            "    invariant self.quantity >= 0\n",
            "\n",
            "fn fail() -> Result[int, Item]:\n",
            "    return Result.Err(Item { quantity: 7 })\n",
            "\n",
            "fn run() -> Result[int, Item]:\n",
            "    let value = fail()?\n",
            "    return Result.Ok(value)\n",
            "\n",
            "fn main():\n",
            "    match run():\n",
            "        case Result.Ok(value):\n",
            "            print(value)\n",
            "        case Result.Err(item):\n",
            "            print(item.quantity)\n",
        ),
        "7\n",
    );
}

#[test]
fn loop_invariants_check_entry_continue_break_and_exit() {
    assert_stdout(
        "loop-invariants",
        concat!(
            "fn main():\n",
            "    var i = 0\n",
            "    while i < 4:\n",
            "        invariant i >= 0\n",
            "        i += 1\n",
            "        if i == 2:\n",
            "            continue\n",
            "        print(i)\n",
        ),
        "1\n3\n4\n",
    );

    let broken_exit = concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while true:\n",
        "        invariant i < 3\n",
        "        i += 1\n",
        "        if i == 3:\n",
        "            break\n",
    );
    assert_trap(
        "loop-invariant-exit",
        broken_exit,
        TrapKind::InvariantFailed,
        "",
    );
}

#[test]
fn effective_predicate_purity_rejects_impure_omitted_defaults() {
    let prelude = concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "struct Flag:\n",
        "    ok: bool = effect()\n",
    );
    // The P2.21 repro at driver level: rejected during checking as a user
    // diagnostic, before any lowering or execution can print 42.
    assert_user_code(
        &format!("{prelude}fn main():\n    requires Flag {{}}.ok\n    print(7)\n"),
        "effective-requires",
        "E2013",
    );
    assert_user_code(
        &format!(
            "{prelude}fn check() -> bool:\n    ensures Flag {{}}.ok\n    return true\nfn main():\n    print(7)\n"
        ),
        "effective-ensures",
        "E2013",
    );
    assert_user_code(
        &format!(
            "{prelude}fn main():\n    var i = 0\n    while i < 1:\n        invariant Flag {{}}.ok\n        i += 1\n"
        ),
        "effective-loop-invariant",
        "E2020",
    );
    assert_user_code(
        &format!(
            "{prelude}struct Guard:\n    flag: Flag\n    invariant Flag {{}}.ok\nfn main():\n    print(7)\n"
        ),
        "effective-structure-invariant",
        "E2020",
    );
    assert_user_code(
        &format!(
            "{prelude}struct Outer:\n    inner: Flag = Flag {{}}\nfn main():\n    requires Outer {{}}.inner.ok\n    print(7)\n"
        ),
        "effective-nested",
        "E2013",
    );

    // Explicitly overriding the field means the predicate never evaluates
    // the effectful default: only the main body's 7 is printed.
    assert_stdout(
        "effective-override",
        &format!("{prelude}fn main():\n    requires Flag {{ ok: true }}.ok\n    print(7)\n"),
        "7\n",
    );
    // Ordinary pure defaults still evaluate normally inside predicates.
    assert_stdout(
        "effective-pure-default",
        concat!(
            "struct Pure:\n",
            "    ok: bool = true\n",
            "fn main():\n",
            "    requires Pure {}.ok\n",
            "    print(7)\n",
        ),
        "7\n",
    );
}

#[test]
fn same_struct_distinct_field_defaults_are_effectively_pure_checked() {
    // P2.21 probe at driver level, in all four predicate contexts:
    // `Flag { b: true }.a` selects the `a` default, whose fresh
    // `Flag { a: true }` selects the other field's effectful default.
    let prelude = concat!(
        "fn effect() -> bool:\n",
        "    print(42)\n",
        "    return true\n",
        "struct Flag:\n",
        "    a: bool = Flag { a: true }.b\n",
        "    b: bool = effect()\n",
    );
    assert_user_code(
        &format!("{prelude}fn main():\n    requires Flag {{ b: true }}.a\n    print(7)\n"),
        "reentry-requires",
        "E2013",
    );
    assert_user_code(
        &format!(
            "{prelude}fn check() -> bool:\n    ensures Flag {{ b: true }}.a\n    return true\nfn main():\n    print(7)\n"
        ),
        "reentry-ensures",
        "E2013",
    );
    assert_user_code(
        &format!(
            "{prelude}fn main():\n    var i = 0\n    while i < 1:\n        invariant Flag {{ b: true }}.a\n        i += 1\n"
        ),
        "reentry-loop-invariant",
        "E2020",
    );
    assert_user_code(
        &format!(
            "{prelude}struct Guard:\n    flag: Flag\n    invariant Flag {{ b: true }}.a\nfn main():\n    print(7)\n"
        ),
        "reentry-structure-invariant",
        "E2020",
    );

    // Pure terminating override: the same shape with a pure `b` default
    // terminates (inner literal supplies `a`) and runs normally.
    assert_stdout(
        "reentry-pure-override",
        concat!(
            "struct Flag:\n",
            "    a: bool = Flag { a: true }.b\n",
            "    b: bool = true\n",
            "fn main():\n",
            "    requires Flag { b: true }.a\n",
            "    print(7)\n",
        ),
        "7\n",
    );
    // Cross-struct pure reentry likewise terminates and runs.
    assert_stdout(
        "reentry-cross-pure",
        concat!(
            "struct A:\n",
            "    a: bool = B {}.flag\n",
            "    flag: bool = true\n",
            "struct B:\n",
            "    flag: bool = A { a: true }.flag\n",
            "fn main():\n",
            "    requires A {}.a\n",
            "    print(7)\n",
        ),
        "7\n",
    );
}

#[test]
fn invalid_phase2_constructs_report_user_codes() {
    assert_user_code(
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "fn main():\n",
            "    let a = Holder { text: \"x\" }\n",
            "    let b = a\n",
            "    print(a.text)\n",
        ),
        "use-after-move",
        "E2001",
    );
    assert_user_code(
        "fn main():\n    var x: int\n    print(x)\n",
        "uninit-local",
        "E2015",
    );
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "fn main():\n",
            "    var p: P\n",
            "    print(p.x)\n",
        ),
        "uninit-field",
        "E2015",
    );
    assert_user_code(
        concat!(
            "fn main():\n",
            "    var xs: [int; 2]\n",
            "    print(xs[1])\n",
        ),
        "uninit-element",
        "E2015",
    );
    assert_user_code(
        "fn main():\n    let xs = [\"a\"; 2]\n    print(xs[0])\n",
        "repeat-copy",
        "E2016",
    );
    assert_user_code(
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    invariant self.balance >= 0\n",
            "fn main():\n",
            "    var a = Account { balance: 1 }\n",
            "    a.balance = -5\n",
        ),
        "invariant-mutation",
        "E2018",
    );
    assert_user_code(
        concat!(
            "struct Bad:\n",
            "    x: int\n",
            "    invariant print(self.x)\n",
            "fn main():\n",
            "    let b = Bad { x: 1 }\n",
        ),
        "invariant-purity",
        "E2020",
    );
    assert_user_code(
        concat!(
            "struct Bad:\n",
            "    x: int\n",
            "    invariant self.x\n",
            "fn main():\n",
            "    let b = Bad { x: 1 }\n",
        ),
        "invariant-bool",
        "E2020",
    );
}

#[test]
fn protected_mutation_paths_report_e2018_and_checked_methods_execute() {
    let prelude = concat!(
        "struct Inner:\n",
        "    value: int\n",
        "    fn set(mut self, v: int):\n",
        "        self.value = v\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "    values: [int; 2]\n",
        "    bytes: buffer\n",
        "    invariant self.inner.value >= 0\n",
        "    fn checked(mut self):\n",
        "        self.inner.value += 1\n",
        "        self.values[0] = 5\n",
        "        buffer_push(self.bytes, 9)\n",
        "struct Plain:\n",
        "    inner: Inner\n",
        "    values: [int; 2]\n",
        "fn main():\n",
        "    let bytes = buffer_new()\n",
        "    var outer = Outer { inner: Inner { value: 1 }, values: [1, 2], bytes: bytes }\n",
        "    var plain = Plain { inner: Inner { value: 1 }, values: [1, 2] }\n",
    );
    let rejected = [
        ("protected-nested", "    outer.inner.value = -1\n"),
        ("protected-compound", "    outer.inner.value -= 2\n"),
        ("protected-receiver", "    outer.inner.set(-1)\n"),
        ("protected-index", "    outer.values[0] = -1\n"),
        ("protected-buffer", "    buffer_push(outer.bytes, 9)\n"),
    ];
    for (label, statement) in rejected {
        let source = format!("{prelude}{statement}");
        assert_user_code(&source, label, "E2018");
    }
    assert_stdout(
        "protected-checked",
        &format!(
            "{prelude}    outer.checked()\n    plain.inner.value = -1\n    print(outer.inner.value)\n    print(outer.values[0])\n    print(buffer_len(outer.bytes))\n    print(plain.inner.value)\n"
        ),
        "2\n5\n1\n-1\n",
    );
}

#[test]
fn read_only_buffer_parameters_report_e2004_but_reads_and_owned_buffers_execute() {
    let rejected = [
        (
            "param-direct",
            concat!(
                "fn observe(b: buffer):\n",
                "    buffer_push(b, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "param-projected",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn observe(holder: Holder):\n",
                "    buffer_push(holder.bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "param-indexed",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "fn observe(holders: [Holder; 1]):\n",
                "    buffer_push(holders[0].bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
        (
            "readonly-self",
            concat!(
                "struct Holder:\n",
                "    bytes: buffer\n",
                "    fn bad(self):\n",
                "        buffer_push(self.bytes, 9)\n",
                "fn main():\n",
                "    return\n",
            ),
        ),
    ];
    for (label, source) in rejected {
        assert_user_code(source, label, "E2004");
        let (codes, internal) = codes_from_check(source, label);
        assert_eq!(codes, vec!["E2004".to_owned()], "{label}");
        assert!(!internal, "{label}");
    }
    // A protected traversal keeps E2018 precedence over E2004 even when
    // the root is also a read-only parameter.
    let (codes, internal) = codes_from_check(
        concat!(
            "struct Guarded:\n",
            "    bytes: buffer\n",
            "    n: int\n",
            "    invariant self.n >= 0\n",
            "fn observe(guarded: Guarded):\n",
            "    buffer_push(guarded.bytes, 9)\n",
            "fn main():\n",
            "    return\n",
        ),
        "param-protected-precedence",
    );
    assert_eq!(codes, vec!["E2018".to_owned()]);
    assert!(!internal);
    // A malformed call keeps only its original diagnostic.
    let (codes, internal) = codes_from_check(
        concat!(
            "fn observe(b: buffer):\n",
            "    buffer_push(b)\n",
            "fn main():\n",
            "    return\n",
        ),
        "param-arity",
    );
    assert_eq!(codes, vec!["E2010".to_owned()]);
    assert!(!internal);

    assert_stdout(
        "readonly-buffer-allowed",
        concat!(
            "struct Holder:\n",
            "    bytes: buffer\n",
            "    fn append(mut self):\n",
            "        buffer_push(self.bytes, 66)\n",
            "fn len_of(b: buffer) -> int:\n",
            "    return buffer_len(b)\n",
            "fn grow(b: buffer):\n",
            "    let c = clone(b)\n",
            "    buffer_push(c, 67)\n",
            "    print(buffer_len(c))\n",
            "fn main():\n",
            "    let b = buffer_new()\n",
            "    buffer_push(b, 65)\n",
            "    print(len_of(b))\n",
            "    grow(b)\n",
            "    print(buffer_len(b))\n",
            "    print(buffer_get(b, 0))\n",
            "    let bytes = buffer_new()\n",
            "    var h = Holder { bytes: bytes }\n",
            "    h.append()\n",
            "    print(buffer_len(h.bytes))\n",
        ),
        "1\n2\n1\n65\n1\n",
    );
}

/// Shared prelude for the P2.26/R1 whole-root borrow-overlap cases:
/// mutating methods replace nested storage, so any borrowed projection
/// of the same root that is still live across the call would dangle.
const BORROW_PRELUDE: &str = concat!(
    "struct Inner:\n",
    "    n: int\n",
    "    m: int\n",
    "    s: string\n",
    "    tag: u8\n",
    "    fn replace(mut self) -> int:\n",
    "        self.n = 99\n",
    "        self.s = \"new\"\n",
    "        return 7\n",
    "    fn read_with(self, extra: int) -> int:\n",
    "        return self.n + extra\n",
    "    fn bump(mut self, amount: int) -> int:\n",
    "        self.n += amount\n",
    "        return self.n\n",
    "    fn checked(mut self) -> int:\n",
    "        self.n += 1\n",
    "        return self.n\n",
    "    fn set_s_len(mut self, s: string) -> int:\n",
    "        self.s = \"new\"\n",
    "        return string_len(s)\n",
    "    fn replace_with(mut self, other: Inner) -> int:\n",
    "        self.n = other.n\n",
    "        self.s = clone(other.s)\n",
    "        return 7\n",
    "    fn read_inner(self, other: Inner) -> int:\n",
    "        return self.n + other.n\n",
    "struct Outer:\n",
    "    inner: Inner\n",
    "    s: string\n",
    "    xs: [Inner; 2]\n",
    "    bytes: buffer\n",
    "    fn replace(mut self) -> int:\n",
    "        self.inner = Inner { n: 99, m: 2, s: \"new\", tag: 66 }\n",
    "        return 7\n",
    "    fn replace_s(mut self) -> string:\n",
    "        self.s = \"new\"\n",
    "        return \"new\"\n",
    "    fn replace_byte(mut self) -> u8:\n",
    "        self.inner.tag = 66\n",
    "        return 66\n",
    "    fn replace_with(mut self, other: Inner) -> int:\n",
    "        self.inner = clone(other)\n",
    "        return 7\n",
    "    fn replace_xs(mut self, xs: [Inner; 2]) -> int:\n",
    "        self.xs = clone(xs)\n",
    "        return 7\n",
    "    fn replace_bytes(mut self, b: buffer) -> int:\n",
    "        self.bytes = clone(b)\n",
    "        return 7\n",
    "    fn set_s(mut self, s: string) -> int:\n",
    "        self.s = \"new\"\n",
    "        return string_len(s)\n",
    "fn make_inner(n: int) -> Inner:\n",
    "    return Inner { n: n, m: 10, s: \"old\", tag: 65 }\n",
    "fn make_outer() -> Outer:\n",
    "    let bytes = buffer_new()\n",
    "    return Outer { inner: make_inner(1), s: \"old\", xs: [make_inner(3), make_inner(4)], bytes: bytes }\n",
    "fn combine(inner: Inner, extra: int) -> int:\n",
    "    return inner.n + extra\n",
    "fn slen_plus(s: string, extra: int) -> int:\n",
    "    return string_len(s) + extra\n",
);

#[test]
fn overlapping_borrowed_projections_report_e2021_before_execution() {
    let rejected = [
        // Assignment target object vs RHS (the R1 canonical example).
        ("borrow-assign-rhs", "    o.inner.n = o.replace()\n"),
        // Earlier call argument vs later argument.
        (
            "borrow-call-args",
            "    print(combine(o.inner, o.replace()))\n",
        ),
        // Read-only method receiver vs argument.
        (
            "borrow-receiver-read",
            "    print(o.inner.read_with(o.replace()))\n",
        ),
        // Mutating method receiver vs argument.
        (
            "borrow-receiver-mut",
            "    print(o.inner.bump(o.replace()))\n",
        ),
        // Index object vs index expression.
        ("borrow-index-object", "    print(o.xs[o.replace()].n)\n"),
        // Binary operands over a string field.
        (
            "borrow-binary-string-eq",
            "    print(o.s == o.replace_s())\n",
        ),
        (
            "borrow-binary-string-concat",
            "    print(o.s + o.replace_s())\n",
        ),
        // Buffer field vs a later mutating argument.
        (
            "borrow-buffer-push",
            "    buffer_push(o.bytes, o.replace_byte())\n",
        ),
        (
            "borrow-buffer-get",
            "    print(buffer_get(o.bytes, o.replace()))\n",
        ),
        // String field and array element as earlier arguments.
        (
            "borrow-string-field-arg",
            "    print(slen_plus(o.s, o.replace()))\n",
        ),
        (
            "borrow-array-element-arg",
            "    print(combine(o.xs[0], o.replace()))\n",
        ),
        // Assignment through an array element, and a mutating index in
        // the target path itself.
        ("borrow-assign-element", "    o.xs[0].n = o.replace()\n"),
        ("borrow-assign-index-expr", "    o.xs[o.replace()].n = 5\n"),
        // Mutating call boundary vs projection arguments: the call
        // itself replaces part of the root after the argument was
        // evaluated into a borrowed temporary.
        (
            "borrow-boundary-struct-arg",
            "    print(o.replace_with(o.inner))\n",
        ),
        (
            "borrow-boundary-array-arg",
            "    print(o.replace_xs(o.xs))\n",
        ),
        (
            "borrow-boundary-buffer-arg",
            "    print(o.replace_bytes(o.bytes))\n",
        ),
        ("borrow-boundary-string-arg", "    print(o.set_s(o.s))\n"),
        (
            "borrow-boundary-projection-receiver",
            "    print(o.inner.set_s_len(o.inner.s))\n",
        ),
        (
            "borrow-boundary-projection-struct-arg",
            "    print(o.inner.replace_with(o.inner))\n",
        ),
        (
            "borrow-boundary-array-element-receiver",
            "    print(o.xs[0].set_s_len(o.xs[0].s))\n",
        ),
    ];
    for (label, statement) in rejected {
        let source = format!(
            "{BORROW_PRELUDE}fn main():\n    var o = make_outer()\n    var p = make_outer()\n{statement}"
        );
        let (codes, internal) = codes_from_check(&source, label);
        assert_eq!(codes, vec!["E2021".to_owned()], "{label}");
        assert!(!internal, "{label}");
    }

    // The rejection happens before MIR lowering/execution: building the
    // canonical case produces no artifact.
    let source = format!(
        "{BORROW_PRELUDE}fn main():\n    var o = make_outer()\n    o.inner.n = o.replace()\n"
    );
    let temp = TempDir::new("borrow-no-artifact");
    let path = temp.write("program.yom", &source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors(), "overlapping borrow must not build");
    assert!(outcome.artifact.is_none(), "no artifact on rejection");
    assert!(!executable.exists(), "no executable on rejection");
}

#[test]
fn borrow_overlap_safe_controls_run_identically_on_both_backends() {
    // Target path with scalar RHS reads, compound assignment, and a
    // sequential read completed before a later mutation statement.
    assert_stdout(
        "borrow-safe-target",
        &format!(
            "{BORROW_PRELUDE}fn main():\n    var o = make_outer()\n    o.inner.n = o.inner.n + 1\n    print(o.inner.n)\n    o.inner.n += o.inner.m\n    print(o.inner.n)\n    let before = o.inner.n\n    print(o.replace())\n    print(before)\n    print(o.inner.n)\n"
        ),
        "2\n12\n7\n12\n99\n",
    );
    // Read-read same root, disjoint roots, an inline clone, and
    // self-mutating receivers with no overlapping hold.
    assert_stdout(
        "borrow-safe-args",
        &format!(
            "{BORROW_PRELUDE}fn main():\n    var o = make_outer()\n    var p = make_outer()\n    print(combine(o.inner, o.inner.n))\n    print(combine(p.inner, o.replace()))\n    print(combine(clone(o.inner), o.replace()))\n    print(o.inner.checked())\n    print(o.inner.bump(o.inner.m))\n    print(o.inner.read_inner(o.inner))\n    print(o.replace_with(clone(o.inner)))\n    print(o.set_s(clone(o.s)))\n    print(p.inner.n)\n"
        ),
        "2\n8\n106\n100\n102\n204\n7\n3\n1\n",
    );
    // A completed scalar binary operand, a mutation sequenced before a
    // read, and a cloned string operand all stay valid.
    assert_stdout(
        "borrow-safe-binary",
        &format!(
            "{BORROW_PRELUDE}fn main():\n    var o = make_outer()\n    print(o.inner.n + o.replace())\n    print(o.inner.n)\n    print(o.replace() + o.inner.n)\n    print(clone(o.s) + o.replace_s())\n    print(o.s)\n"
        ),
        "8\n99\n106\noldnew\nnew\n",
    );
    // Buffer push with a scalar read of the same root, plus valid
    // MakeString literal execution on both backends.
    assert_stdout(
        "borrow-safe-buffer",
        &format!(
            "{BORROW_PRELUDE}fn greet() -> string:\n    return \"hi\"\nfn main():\n    var o = make_outer()\n    buffer_push(o.bytes, o.inner.tag)\n    print(buffer_len(o.bytes))\n    print(buffer_get(o.bytes, 0))\n    print(\"literal\")\n    print(greet())\n    print(o.s + \"!\")\n"
        ),
        "1\n65\nliteral\nhi\nold!\n",
    );
}

#[test]
fn string_move_drop_and_counter_exactness() {
    assert_stdout(
        "string-counts",
        concat!(
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let a = \"one\"\n",
            "    let b = a\n",
            "    let c = clone(b)\n",
            "    print(live_allocations() - base)\n",
            "    print(b)\n",
            "    let d = b + c\n",
            "    print(live_allocations() - base)\n",
            "    print(alloc_count() - free_count())\n",
            "    print(d)\n",
        ),
        "2\none\n3\n3\noneone\n",
    );
}

#[test]
fn buffer_clone_and_exact_allocator_counters() {
    assert_stdout(
        "buffer-counts",
        concat!(
            "fn main():\n",
            "    let base_alloc = alloc_count()\n",
            "    let base_free = free_count()\n",
            "    let base_live = live_allocations()\n",
            "    let b = buffer_new()\n",
            "    var i: u8 = 0\n",
            "    while i < 20:\n",
            "        buffer_push(b, i)\n",
            "        i += 1\n",
            "    print(alloc_count() - base_alloc)\n",
            "    print(free_count() - base_free)\n",
            "    print(live_allocations() - base_live)\n",
            "    let c = clone(b)\n",
            "    buffer_push(c, 65)\n",
            "    print(buffer_len(b))\n",
            "    print(buffer_len(c))\n",
            "    print(buffer_get(c, 20))\n",
            "    print(live_allocations() - base_live)\n",
        ),
        "4\n2\n2\n20\n21\n65\n4\n",
    );
}

#[test]
fn partial_struct_and_array_drop_only_initialized_owned_parts() {
    assert_stdout(
        "partial-init",
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "    n: int\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var h: Holder\n",
            "    h.text = \"first\"\n",
            "    h.text = \"second\"\n",
            "    print(live_allocations() - base)\n",
            "    print(h.text)\n",
            "    var xs: [string; 2]\n",
            "    xs[0] = \"elem\"\n",
            "    print(xs[0])\n",
            "    print(live_allocations() - base)\n",
        ),
        "2\nsecond\nelem\n4\n",
    );
}

#[test]
fn early_return_and_nested_scopes_drop_exactly_once() {
    assert_stdout(
        "early-return",
        concat!(
            "fn make(tag: string, flag: bool) -> int:\n",
            "    let first = tag + \"-first\"\n",
            "    let second = tag + \"-second\"\n",
            "    if flag:\n",
            "        let inner = tag + \"-inner\"\n",
            "        print(inner)\n",
            "        return 1\n",
            "    print(second)\n",
            "    return 2\n",
            "\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    print(make(\"a\", true))\n",
            "    print(live_allocations() - base)\n",
            "    print(make(\"b\", false))\n",
            "    print(live_allocations() - base)\n",
        ),
        "a-inner\n1\n0\nb-second\n2\n0\n",
    );
}

#[test]
fn branch_move_reassignment_uses_drop_flags() {
    assert_stdout(
        "branch-move",
        concat!(
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var kept = \"initial\"\n",
            "    if true:\n",
            "        let moved = kept\n",
            "        kept = \"replaced\"\n",
            "        print(moved)\n",
            "    else:\n",
            "        kept = \"other\"\n",
            "    print(kept)\n",
            "    print(live_allocations() - base)\n",
        ),
        "initial\nreplaced\n1\n",
    );
}

#[test]
fn loop_move_and_reassignment_drop_previous_values() {
    assert_stdout(
        "loop-move",
        concat!(
            "fn main():\n",
            "    var s = \"x\"\n",
            "    var i = 0\n",
            "    while i < 2:\n",
            "        let t = s\n",
            "        s = \"y\"\n",
            "        print(t)\n",
            "        i += 1\n",
            "    print(s)\n",
            "    print(live_allocations())\n",
        ),
        "x\ny\ny\n1\n",
    );
}

#[test]
fn empty_arrays_and_bounds_traps_receive_exact_spans() {
    let source = concat!(
        "fn main():\n",
        "    var xs: [int; 0] = []\n",
        "    print(0)\n",
        "    print(xs[0])\n",
    );
    let span = assert_trap("empty-array", source, TrapKind::BoundsCheck, "0\n");
    assert_eq!(&source[span.start()..span.end()], "xs[0]");

    let negative = concat!(
        "fn main():\n",
        "    let xs: [int; 2] = [1, 2]\n",
        "    print(xs[-1])\n",
    );
    let span = assert_trap("negative-bounds", negative, TrapKind::BoundsCheck, "");
    assert_eq!(&negative[span.start()..span.end()], "xs[-1]");

    let assignment = concat!(
        "fn main():\n",
        "    var xs: [int; 2] = [1, 2]\n",
        "    xs[2] = 3\n",
    );
    let span = assert_trap("assign-bounds", assignment, TrapKind::BoundsCheck, "");
    assert_eq!(&assignment[span.start()..span.end()], "xs[2]");

    let buffer = concat!(
        "fn main():\n",
        "    let b = buffer_new()\n",
        "    buffer_push(b, 1)\n",
        "    print(buffer_get(b, 1))\n",
    );
    let span = assert_trap("buffer-bounds", buffer, TrapKind::BoundsCheck, "");
    assert_eq!(&buffer[span.start()..span.end()], "buffer_get(b, 1)");
}

#[test]
fn ownership_branch_loop_and_borrow_rejections() {
    assert_user_code(
        concat!(
            "fn main():\n",
            "    let s = \"x\"\n",
            "    if true:\n",
            "        let t = s\n",
            "        print(t)\n",
            "    print(s)\n",
        ),
        "branch-move-after-join",
        "E2001",
    );
    assert_user_code(
        concat!(
            "fn main():\n",
            "    let s = \"x\"\n",
            "    var i = 0\n",
            "    while i < 1:\n",
            "        let t = s\n",
            "        print(t)\n",
            "        i += 1\n",
        ),
        "loop-move",
        "E2001",
    );
    assert_user_code(
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "fn main():\n",
            "    let h = Holder { text: \"x\" }\n",
            "    let t = h.text\n",
            "    print(t)\n",
        ),
        "partial-move-field",
        "E2001",
    );
    assert_user_code(
        concat!(
            "fn main():\n",
            "    let xs: [string; 2] = [\"a\", \"b\"]\n",
            "    let t = xs[0]\n",
            "    print(t)\n",
        ),
        "partial-move-element",
        "E2001",
    );
    assert_user_code(
        concat!(
            "fn identity(s: string) -> string:\n",
            "    return s\n",
            "fn main():\n",
            "    print(identity(\"x\"))\n",
        ),
        "borrowed-return",
        "E2001",
    );
    assert_user_code(
        concat!(
            "fn steal(s: string):\n",
            "    let t = s\n",
            "    print(t)\n",
            "fn main():\n",
            "    steal(\"x\")\n",
        ),
        "borrowed-param-move",
        "E2001",
    );
    assert_user_code(
        concat!(
            "fn main():\n",
            "    var x: int\n",
            "    if true:\n",
            "        x = 1\n",
            "    print(x)\n",
        ),
        "maybe-uninit-join",
        "E2015",
    );
    assert_user_code(
        concat!(
            "fn main():\n",
            "    var x: int\n",
            "    while false:\n",
            "        x = 1\n",
            "    print(x)\n",
        ),
        "uninit-loop",
        "E2015",
    );
}

#[test]
fn reinit_after_move_and_clone_return_are_allowed() {
    assert_stdout(
        "reinit",
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "    n: int\n",
            "fn make() -> Holder:\n",
            "    let h = Holder { text: \"made\", n: 7 }\n",
            "    return h\n",
            "fn duplicate(h: Holder) -> Holder:\n",
            "    return clone(h)\n",
            "fn label(h: Holder) -> string:\n",
            "    return clone(h.text)\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    var s = \"a\"\n",
            "    let t = s\n",
            "    s = \"b\"\n",
            "    print(t)\n",
            "    print(s)\n",
            "    let h = make()\n",
            "    let d = duplicate(h)\n",
            "    print(d.text)\n",
            "    print(label(h))\n",
            "    print(h.n)\n",
            "    print(live_allocations() - base)\n",
        ),
        "a\nb\nmade\nmade\n7\n6\n",
    );
}

#[test]
fn struct_validation_method_receiver_and_invariant_ripple() {
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "fn main():\n",
            "    let p = P { }\n",
        ),
        "missing-field",
        "E2017",
    );
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "fn main():\n",
            "    let p = P { x: 1, x: 2 }\n",
        ),
        "duplicate-field",
        "E2017",
    );
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "fn main():\n",
            "    let p = P { x: 1, y: 2 }\n",
        ),
        "unknown-field",
        "E2017",
    );
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "    fn bad(self):\n",
            "        self.x = 1\n",
            "fn main():\n",
            "    let p = P { x: 1 }\n",
        ),
        "immutable-self",
        "E2004",
    );
    assert_user_code(
        concat!(
            "struct P:\n",
            "    x: int\n",
            "    fn bump(mut self):\n",
            "        self.x += 1\n",
            "fn main():\n",
            "    let p = P { x: 1 }\n",
            "    p.bump()\n",
        ),
        "mut-method-on-let",
        "E2004",
    );
    assert_stdout(
        "invariant-ripple",
        concat!(
            "struct Guard:\n",
            "    x: int\n",
            "    invariant self.x > 0\n",
            "    fn ripple(mut self):\n",
            "        self.x = -1\n",
            "        self.x = 2\n",
            "fn main():\n",
            "    var g = Guard { x: 1 }\n",
            "    g.ripple()\n",
            "    print(g.x)\n",
        ),
        "2\n",
    );
}

#[test]
fn loop_invariant_in_test_declaration_and_failure_order() {
    assert_stdout(
        "test-invariant-ok",
        concat!(
            "test \"loop\":\n",
            "    var i = 0\n",
            "    while i < 2:\n",
            "        invariant i >= 0\n",
            "        i += 1\n",
            "    assert i == 2\n",
            "\n",
            "fn main():\n",
            "    print(\"ok\")\n",
        ),
        "ok\n",
    );

    let source = concat!(
        "test \"loop-fail\":\n",
        "    var i = 0\n",
        "    while true:\n",
        "        invariant i < 1\n",
        "        i += 1\n",
    );
    let (sources, verified) = verified_module(source);
    let result = Interpreter::new().run_test(&verified, 0);
    match result.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::InvariantFailed,
            span: Some(span),
        } => {
            assert_eq!(&source[span.start()..span.end()], "invariant i < 1");
            let _ = &sources;
        }
        other => panic!("expected invariant trap, got {other:?}"),
    }
    let path = TempDir::new("test-invariant-native");
    let source_path = path.write("program.yom", source);
    let outcome = yom_driver::test_file(&source_path, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("test report");
    assert_eq!(report.failed, 1);
    assert!(
        report.tests[0]
            .message
            .as_deref()
            .is_some_and(|message| message.contains("invariant failed")),
        "{:?}",
        report.tests[0].message
    );

    let loop_entry_fail = concat!(
        "fn main():\n",
        "    print(\"start\")\n",
        "    var i = 0\n",
        "    while i < 0:\n",
        "        invariant i > 0\n",
        "        print(\"body\")\n",
        "    print(\"end\")\n",
    );
    let span = assert_trap(
        "loop-entry-invariant",
        loop_entry_fail,
        TrapKind::InvariantFailed,
        "start\n",
    );
    assert_eq!(
        &loop_entry_fail[span.start()..span.end()],
        "invariant i > 0"
    );

    let continue_fail = concat!(
        "fn main():\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        invariant i < 2\n",
        "        i += 1\n",
        "        if i == 2:\n",
        "            continue\n",
    );
    let span = assert_trap(
        "loop-continue-invariant",
        continue_fail,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(&continue_fail[span.start()..span.end()], "invariant i < 2");

    assert_user_code(
        concat!(
            "struct P:\n",
            "    text: string\n",
            "    x: int\n",
            "fn main():\n",
            "    let p = P { text: \"a\", x: 1 }\n",
            "    let q = p\n",
            "    var i = 0\n",
            "    while i < 1:\n",
            "        invariant p.x > 0\n",
            "        i += 1\n",
        ),
        "invariant-moved",
        "E2001",
    );

    assert_user_code(
        concat!(
            "fn main():\n",
            "    var x: int\n",
            "    while false:\n",
            "        invariant x > 0\n",
            "    print(0)\n",
        ),
        "invariant-uninit",
        "E2015",
    );
}

#[test]
fn arrays_of_structs_and_strings_execute() {
    assert_stdout(
        "struct-arrays",
        concat!(
            "struct Vec2:\n",
            "    x: int\n",
            "    y: int\n",
            "struct Named:\n",
            "    text: string\n",
            "    n: int\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let ps: [Vec2; 2] = [Vec2 { x: 1, y: 2 }, Vec2 { x: 3, y: 4 }]\n",
            "    print(ps[0].x + ps[1].y)\n",
            "    var once = [Vec2 { x: 5, y: 6 }; 2]\n",
            "    print(once[1].x)\n",
            "    var named: [Named; 2] = [Named { text: \"a\", n: 1 }, Named { text: \"b\", n: 2 }]\n",
            "    named[1].text = \"c\"\n",
            "    print(named[0].text)\n",
            "    print(named[1].text)\n",
            "    print(named[1].n)\n",
            "    print(live_allocations() - base)\n",
        ),
        "5\n5\na\nc\n2\n11\n",
    );
}

#[test]
fn struct_default_evaluation_order_is_declaration_order() {
    assert_stdout(
        "default-order",
        concat!(
            "fn first() -> int:\n",
            "    print(\"first\")\n",
            "    return 1\n",
            "fn second() -> int:\n",
            "    print(\"second\")\n",
            "    return 2\n",
            "struct Sequential:\n",
            "    a: int = first()\n",
            "    b: int = second()\n",
            "fn main():\n",
            "    let x = Sequential { }\n",
            "    print(x.a + x.b)\n",
        ),
        "first\nsecond\n3\n",
    );
}

#[test]
fn explicit_struct_fields_evaluate_in_source_order_before_defaults() {
    // P2.25 / ADR-008: explicit initializers run left to right as written,
    // not in declaration order, in both backends.
    assert_stdout(
        "explicit-field-order",
        concat!(
            "fn mark(v: int) -> int:\n",
            "    print(v)\n",
            "    return v\n",
            "struct Pair:\n",
            "    first: int\n",
            "    second: int\n",
            "fn main():\n",
            "    let p = Pair { second: mark(2), first: mark(1) }\n",
            "    print(p.first)\n",
        ),
        "2\n1\n1\n",
    );

    // The ADR-008 four-field fixture: explicit `d` and `b` print 40, 20
    // first (their defaults are overridden and never evaluated), then the
    // omitted `a` and `c` defaults print 1, 3 in declaration order. The
    // invariant sums every field, so it can only pass once all fields --
    // explicit and defaulted -- are initialized.
    assert_stdout(
        "explicit-before-defaults",
        concat!(
            "fn mark(v: int) -> int:\n",
            "    print(v)\n",
            "    return v\n",
            "struct Example:\n",
            "    a: int = mark(1)\n",
            "    b: int = mark(2)\n",
            "    c: int = mark(3)\n",
            "    d: int = mark(4)\n",
            "    invariant self.a + self.b + self.c + self.d == 64\n",
            "fn main():\n",
            "    let e = Example { d: mark(40), b: mark(20) }\n",
            "    print(e.a)\n",
            "    print(e.b)\n",
            "    print(e.c)\n",
            "    print(e.d)\n",
        ),
        "40\n20\n1\n3\n1\n20\n3\n40\n",
    );
}

#[test]
fn grouped_contract_and_invariant_traps_report_full_clause_spans() {
    let requires = concat!(
        "fn blocked():\n",
        "    requires ((false))\n",
        "    print(\"unreachable\")\n",
        "fn main():\n",
        "    blocked()\n",
    );
    let span = assert_trap(
        "grouped-requires",
        requires,
        TrapKind::PreconditionFailed,
        "",
    );
    assert_eq!(&requires[span.start()..span.end()], "requires ((false))");

    let ensures = concat!(
        "fn check() -> int:\n",
        "    ensures ((result == 99))\n",
        "    return 1\n",
        "fn main():\n",
        "    print(check())\n",
    );
    let span = assert_trap(
        "grouped-ensures",
        ensures,
        TrapKind::PostconditionFailed,
        "",
    );
    assert_eq!(
        &ensures[span.start()..span.end()],
        "ensures ((result == 99))"
    );

    let invariant = concat!(
        "struct Guarded:\n",
        "    x: int\n",
        "    invariant ((self.x > 0))\n",
        "fn main():\n",
        "    let g = Guarded { x: -1 }\n",
        "    print(g.x)\n",
    );
    let span = assert_trap(
        "grouped-invariant",
        invariant,
        TrapKind::InvariantFailed,
        "",
    );
    assert_eq!(
        &invariant[span.start()..span.end()],
        "invariant ((self.x > 0))"
    );
}

#[test]
fn assignment_after_a_max_size_initializer_executes() {
    // `-1` plus 63 additions is exactly the 128-node expression budget;
    // the assignment statement after it must still parse and run.
    let initializer = format!("-1{}", " + 1".repeat(63));
    let source = format!("fn main():\n    var x = {initializer}\n    x = 2\n    print(x)\n");
    assert_stdout("assignment-budget", &source, "2\n");
}

#[test]
fn empty_and_escaped_strings_work() {
    assert_stdout(
        "strings-empty-escaped",
        concat!(
            "fn main():\n",
            "    let empty = \"\"\n",
            "    print(string_len(empty))\n",
            "    print(empty == \"\")\n",
            "    print(empty + \"x\")\n",
            "    let escaped = \"a\\tb\\n\\\"c\\\\\"\n",
            "    print(string_len(escaped))\n",
            "    print(escaped == \"a\\tb\\n\\\"c\\\\\")\n",
        ),
        "0\ntrue\nx\n7\ntrue\n",
    );
}

#[test]
fn old_captures_scalar_projections_at_entry() {
    assert_stdout(
        "old-valid",
        concat!(
            "struct Account:\n",
            "    balance: int\n",
            "    fn deposit(mut self, amount: int):\n",
            "        requires amount > 0\n",
            "        ensures self.balance == old(self.balance) + amount\n",
            "        self.balance += amount\n",
            "    fn withdraw(mut self, amount: int):\n",
            "        requires amount > 0\n",
            "        requires amount <= self.balance\n",
            "        ensures self.balance == old(self.balance) - amount\n",
            "        self.balance -= amount\n",
            "struct Inner:\n",
            "    v: int\n",
            "struct Outer:\n",
            "    inner: Inner\n",
            "fn add_one(x: int) -> int:\n",
            "    ensures result == old(x) + 1\n",
            "    return x + 1\n",
            "fn void_check(x: int):\n",
            "    ensures old(x) >= 0\n",
            "    print(x)\n",
            "fn inner_value(o: Outer) -> int:\n",
            "    ensures result == old(o.inner.v)\n",
            "    return o.inner.v\n",
            "fn main():\n",
            "    var a = Account { balance: 5 }\n",
            "    a.deposit(3)\n",
            "    a.withdraw(2)\n",
            "    print(a.balance)\n",
            "    print(add_one(4))\n",
            "    void_check(7)\n",
            "    let o = Outer { inner: Inner { v: 3 } }\n",
            "    print(inner_value(o))\n",
        ),
        "6\n5\n7\n3\n",
    );
}

#[test]
fn old_postcondition_failures_trap_after_body_effects() {
    let source = concat!(
        "fn broken(x: int) -> int:\n",
        "    ensures result == old(x) + 2\n",
        "    return x + 1\n",
        "fn main():\n",
        "    print(broken(1))\n",
    );
    let span = assert_trap(
        "old-postcondition",
        source,
        TrapKind::PostconditionFailed,
        "",
    );
    assert!(source[span.start()..span.end()].starts_with("ensures result == old(x) + 2"));

    let method = concat!(
        "struct Account:\n",
        "    balance: int\n",
        "    fn bad(mut self, amount: int):\n",
        "        ensures self.balance == old(self.balance) + amount + 1\n",
        "        self.balance += amount\n",
        "        print(self.balance)\n",
        "fn main():\n",
        "    var a = Account { balance: 5 }\n",
        "    a.bad(3)\n",
    );
    assert_trap(
        "old-method-postcondition",
        method,
        TrapKind::PostconditionFailed,
        "8\n",
    );
}

#[test]
fn invalid_old_captures_report_e2019() {
    let cases = [
        (
            "old-in-requires",
            concat!(
                "fn bad(x: int) -> bool:\n",
                "    requires old(x) > 0\n",
                "    return true\n",
            ),
        ),
        (
            "old-result",
            concat!(
                "fn bad(x: int) -> int:\n",
                "    ensures result == old(result)\n",
                "    return x\n",
            ),
        ),
        (
            "old-string-param",
            concat!(
                "fn bad(s: string) -> bool:\n",
                "    ensures old(s) == \"\"\n",
                "    return true\n",
            ),
        ),
        (
            "old-string-field",
            concat!(
                "struct Holder:\n",
                "    text: string\n",
                "    fn bad(self) -> bool:\n",
                "        ensures old(self.text) == \"\"\n",
                "        return true\n",
                "fn main():\n",
                "    let h = Holder { text: \"x\" }\n",
                "    print(h.bad())\n",
            ),
        ),
        (
            "old-struct-param",
            concat!(
                "struct Point:\n",
                "    x: int\n",
                "fn bad(p: Point) -> int:\n",
                "    ensures old(p) == p\n",
                "    return p.x\n",
                "fn main():\n",
                "    print(bad(Point { x: 1 }))\n",
            ),
        ),
        (
            "old-literal",
            concat!(
                "fn bad(x: int) -> bool:\n",
                "    ensures old(1) == x\n",
                "    return true\n",
            ),
        ),
        (
            "old-expression",
            concat!(
                "fn bad(x: int) -> bool:\n",
                "    ensures old(x + 1) == 2\n",
                "    return true\n",
            ),
        ),
        (
            "old-nested",
            concat!(
                "fn bad(x: int) -> bool:\n",
                "    ensures old(old(x)) == x\n",
                "    return true\n",
            ),
        ),
        (
            "old-call",
            concat!(
                "fn helper(x: int) -> int:\n",
                "    return x\n",
                "fn bad(x: int) -> bool:\n",
                "    ensures old(helper(x)) == x\n",
                "    return true\n",
            ),
        ),
        (
            "old-in-body",
            concat!(
                "fn bad(x: int) -> int:\n",
                "    let y = old(x)\n",
                "    return y\n",
            ),
        ),
        (
            "old-in-invariant",
            concat!(
                "struct Bad:\n",
                "    x: int\n",
                "    invariant old(self.x) > 0\n",
                "fn main():\n",
                "    let b = Bad { x: 1 }\n",
            ),
        ),
    ];
    for (label, source) in cases {
        assert_user_code(source, label, "E2019");
    }
}

#[test]
fn phase2_valid_fixtures_check_and_run_with_parity_and_expected_output() {
    let expected = [
        (
            "valid/owned_heap.yom",
            "alpha\nalpha\nalpha-alpha\n11\n3\n3\n",
        ),
        ("valid/struct_methods.yom", "5\n7\n7\ntag\n1\n3\n"),
        ("valid/copyability.yom", "3\n9\n9\n1\n10\n"),
        (
            "valid/strings.yom",
            "0\ntrue\nhéllo\n6\nhéllo!\ntrue\ntrue\n4\n",
        ),
        ("valid/arrays_bounds.yom", "149\n7\na\nc\nx\ny\n12\n10\n"),
        ("valid/buffers.yom", "5\n65\n69\n5\n6\n33\n4\n0\n4\n"),
        (
            "valid/drop_elaboration.yom",
            "b\none\n4\ninner\n1\nsecondfirst\n2\n4\n",
        ),
        ("valid/memory_instrumentation.yom", "9\n9\n9\n0\n"),
        ("valid/invariants_loops.yom", "8\n8\n5\n"),
        ("valid/old_captures.yom", "10\n11\n9\n"),
        (
            "valid/ownership_stress.yom",
            "main\n7\nmain\nmain\nloop-b\nloop-c\nloop-b\n10\n4\n",
        ),
    ];
    for (relative, output) in expected {
        check_fixture_clean(relative);
        let source = fs::read_to_string(fixture_path(relative)).expect("fixture readable");
        let label = relative.replace('/', "-");
        assert_stdout(&label, &source, output);
    }
}

#[test]
fn phase2_invalid_fixtures_report_expected_user_codes() {
    let expected = [
        ("invalid/use_after_move.yom", "E2001"),
        ("invalid/partial_move.yom", "E2001"),
        ("invalid/uninitialized_local.yom", "E2015"),
        ("invalid/uninitialized_field.yom", "E2015"),
        ("invalid/one_branch_init.yom", "E2015"),
        ("invalid/implicit_copy.yom", "E2016"),
        ("invalid/struct_errors.yom", "E2017"),
        ("invalid/invariant_mutation.yom", "E2018"),
        ("invalid/invalid_old_owned.yom", "E2019"),
        ("invalid/invalid_old_call.yom", "E2019"),
        ("invalid/invalid_invariant.yom", "E2020"),
        ("invalid/borrow_overlap.yom", "E2021"),
    ];
    for (relative, code) in expected {
        let codes = fixture_codes(relative);
        assert_eq!(
            codes,
            vec![code.to_owned()],
            "{relative} diagnostics mismatch"
        );
    }

    let bounds = fs::read_to_string(fixture_path("invalid/bounds_trap.yom"))
        .expect("bounds fixture readable");
    assert_trap("bounds-fixture", &bounds, TrapKind::BoundsCheck, "1\n");

    let invariant = fs::read_to_string(fixture_path("invalid/invariant_fail.yom"))
        .expect("invariant fixture readable");
    assert_trap(
        "invariant-fixture",
        &invariant,
        TrapKind::InvariantFailed,
        "before\n",
    );
}

#[test]
fn short_circuit_heap_temporaries_drop_on_both_paths() {
    assert_stdout(
        "short-circuit-temps",
        concat!(
            "fn rhs_true() -> bool:\n",
            "    print(\"rhs\")\n",
            "    return true\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    let a = (\"a\" + \"b\") == \"xx\" and rhs_true()\n",
            "    let b = (\"a\" + \"b\") == \"zz\" or rhs_true()\n",
            "    let c = (\"a\" + \"b\") == \"xx\" or (\"c\" + \"d\") == \"cd\"\n",
            "    print(a)\n",
            "    print(b)\n",
            "    print(c)\n",
            "    print(live_allocations() - base)\n",
        ),
        "rhs\nfalse\ntrue\ntrue\n0\n",
    );

    assert_stdout(
        "short-circuit-enclosing-call",
        concat!(
            "fn f() -> bool:\n",
            "    print(\"f\")\n",
            "    return true\n",
            "fn g(a: string, b: bool):\n",
            "    print(a)\n",
            "    print(b)\n",
            "fn main():\n",
            "    let s = \"a\"\n",
            "    g(s + \"b\", true and f())\n",
        ),
        "f\nab\ntrue\n",
    );

    assert_stdout(
        "short-circuit-contracts-invariants",
        concat!(
            "fn f():\n",
            "    requires (\"a\" + \"b\") == \"ab\" or true\n",
            "    return\n",
            "struct Guard:\n",
            "    x: int\n",
            "    invariant (\"a\" + \"b\") == \"ab\" or true\n",
            "fn check_guard() -> int:\n",
            "    let g = Guard { x: 1 }\n",
            "    return g.x\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    f()\n",
            "    print(check_guard())\n",
            "    var i = 0\n",
            "    while i < 2:\n",
            "        invariant (\"a\" + \"b\") == \"ab\" or true\n",
            "        i += 1\n",
            "    print(live_allocations() - base)\n",
        ),
        "1\n0\n",
    );
}

#[test]
fn aggregate_joins_reject_partially_initialized_fields() {
    assert_user_code(
        concat!(
            "struct H:\n",
            "    text: string\n",
            "fn make() -> H:\n",
            "    return H { text: \"made\" }\n",
            "fn main():\n",
            "    var h: H\n",
            "    if false:\n",
            "        h = make()\n",
            "    print(h.text)\n",
        ),
        "b2-struct-join",
        "E2015",
    );
    assert_user_code(
        concat!(
            "struct Holder:\n",
            "    text: string\n",
            "    n: int\n",
            "fn make() -> Holder:\n",
            "    return Holder { text: \"made\", n: 1 }\n",
            "fn main():\n",
            "    var flag = false\n",
            "    var h: Holder\n",
            "    if flag:\n",
            "        h = make()\n",
            "    print(h.n)\n",
        ),
        "b2-int-join",
        "E2015",
    );
    assert_user_code(
        concat!(
            "fn make_arr() -> [string; 2]:\n",
            "    return [\"a\", \"b\"]\n",
            "fn main():\n",
            "    var xs: [string; 2]\n",
            "    if false:\n",
            "        xs = make_arr()\n",
            "    print(xs[0])\n",
        ),
        "b2-array-join",
        "E2015",
    );
    assert_stdout(
        "b2-control",
        concat!(
            "struct H:\n",
            "    text: string\n",
            "fn make() -> H:\n",
            "    return H { text: \"made\" }\n",
            "fn main():\n",
            "    var h: H\n",
            "    h = make()\n",
            "    print(h.text)\n",
        ),
        "made\n",
    );
}

#[test]
fn clone_of_void_is_a_user_error() {
    assert_user_code(
        concat!("fn main():\n", "    let x = clone(print(1))\n",),
        "clone-void-print",
        "E2005",
    );
    assert_user_code(
        concat!(
            "fn v():\n",
            "    return\n",
            "fn main():\n",
            "    let x = clone(v())\n",
        ),
        "clone-void-call",
        "E2005",
    );
}

#[test]
fn aggregate_handle_slots_copy_clone_independently_and_clean_up() {
    assert_stdout(
        "aggregate-handle-slots",
        concat!(
            "struct Tiny:\n",
            "    x: u8\n",
            "struct Mixed:\n",
            "    a: u8\n",
            "    child: Tiny\n",
            "    tail: u8\n",
            "struct EmptyField:\n",
            "    xs: [u8; 0]\n",
            "struct Wide:\n",
            "    a: int\n",
            "    b: int\n",
            "    c: int\n",
            "fn main():\n",
            "    let base = live_allocations()\n",
            "    if true:\n",
            "        let t = Tiny { x: 7 }\n",
            "        let m = Mixed { a: 1, child: t, tail: 9 }\n",
            "        print(t.x)\n",
            "        print(m.a)\n",
            "        print(m.child.x)\n",
            "        print(m.tail)\n",
            "        var m3 = clone(m)\n",
            "        m3.tail = 10\n",
            "        m3.child = Tiny { x: 42 }\n",
            "        print(m.child.x)\n",
            "        print(m3.child.x)\n",
            "        print(m.tail)\n",
            "        print(m3.tail)\n",
            "        var t2 = t\n",
            "        t2.x = 5\n",
            "        print(t.x)\n",
            "        print(t2.x)\n",
            "        var ts: [Tiny; 3] = [Tiny { x: 1 }, Tiny { x: 2 }, Tiny { x: 3 }]\n",
            "        let ts_copy = ts\n",
            "        ts[1] = Tiny { x: 20 }\n",
            "        print(ts[0].x)\n",
            "        print(ts[1].x)\n",
            "        print(ts_copy[1].x)\n",
            "        print(ts[2].x)\n",
            "        var us: [u8; 3] = [4, 5, 6]\n",
            "        let us_copy = us\n",
            "        us[1] = 50\n",
            "        print(us[0])\n",
            "        print(us[1])\n",
            "        print(us_copy[1])\n",
            "        print(us[2])\n",
            "        let e = EmptyField { xs: [] }\n",
            "        let e2 = clone(e)\n",
            "        var ws: [Wide; 2] = [Wide { a: 1, b: 2, c: 3 }, Wide { a: 4, b: 5, c: 6 }]\n",
            "        let ws_copy = ws\n",
            "        ws[1].c = 60\n",
            "        print(ws[0].c)\n",
            "        print(ws[1].c)\n",
            "        print(ws_copy[1].c)\n",
            "        print(ws_copy[1].a + ws_copy[1].b)\n",
            "    print(live_allocations() - base)\n",
        ),
        "7\n1\n7\n9\n7\n42\n9\n10\n7\n5\n1\n20\n2\n3\n4\n50\n5\n6\n3\n60\n6\n9\n0\n",
    );
}
