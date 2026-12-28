//! Phase 3 borrow representation tests (P3.02): the exact
//! caller-side `Borrow`/`BorrowMut`/`EndBorrow` windows lowered
//! around user calls, and unchanged execution on both backends.
//! Source-level holds (E2021/E2001) and scalar snapshotting are
//! preserved controls; they are covered in depth by `phase3.rs`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_hir::lower_module as lower_hir;
use yom_lexer::lex;
use yom_mir::{
    CallTarget, ExecutionOutcome, ExecutionResult, InstructionKind, Interpreter, MirFunction,
    MirModule, VerifiedMir, lower_module, verify_module,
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
        .join("borrows")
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
            "yom-borrows-{label}-{}-{counter}",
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

fn lowered_module(source: &str) -> MirModule {
    let mut sources = SourceMap::new();
    let id = sources.add_file("borrows.yom", source);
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
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    mir
}

fn verified_module(source: &str) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("borrows.yom", source);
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
    assert!(ownership.is_empty(), "ownership: {ownership:?}");
    let verified = verify_module(&mir).expect("MIR verifies");
    (sources, verified)
}

fn assert_codes(source: &str, label: &str, expected: &[&str]) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let outcome = check_file(&path);
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    let expected: Vec<String> = expected.iter().map(|code| code.to_string()).collect();
    assert_eq!(codes, expected, "{label}");
    assert!(
        !outcome.internal,
        "{label}: diagnostic must not be internal"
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

/// Source-level borrowed-return rejection (P3.05 parity): exactly
/// the user diagnostic `E2001`, never the verifier's internal
/// `E9000`, and a build attempt produces no artifact.
fn assert_borrowed_return_e2001(label: &str, source: &str) {
    let temp = TempDir::new(label);
    let path = temp.write("program.yom", source);
    let executable = temp.join(&executable_name("program-bin"));
    let outcome = build_file(&path, &executable);
    assert!(outcome.has_errors(), "{label}: borrowed return must fail");
    let codes: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    assert_eq!(
        codes,
        vec!["E2001".to_owned()],
        "{label}: source E2001 parity"
    );
    assert!(!outcome.internal, "{label}: must not be internal E9000");
    assert!(outcome.artifact.is_none(), "{label}: no artifact on E2001");
    assert!(!executable.exists(), "{label}: no executable file on E2001");
}

fn find_function<'a>(module: &'a MirModule, name: &str) -> &'a MirFunction {
    // Methods are flattened to `Struct.method` MIR names.
    let dotted = format!(".{name}");
    module
        .functions
        .iter()
        .find(|function| function.name == name || function.name.ends_with(&dotted))
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

fn local_name(function: &MirFunction, kind: &InstructionKind) -> String {
    let (arg_index, local) = match kind {
        InstructionKind::Borrow { arg_index, local }
        | InstructionKind::BorrowMut { arg_index, local }
        | InstructionKind::EndBorrow { arg_index, local } => (*arg_index, *local),
        _ => unreachable!("local_name called for a non-marker"),
    };
    let prefix = if matches!(kind, InstructionKind::BorrowMut { .. }) {
        "BorrowMut"
    } else if matches!(kind, InstructionKind::Borrow { .. }) {
        "Borrow"
    } else {
        "EndBorrow"
    };
    let name = function
        .locals
        .get(local.index())
        .map(|entry| entry.name.as_str())
        .unwrap_or("invalid");
    format!("{prefix}({arg_index},{name})")
}

/// The marker window around every call to `callee` in `caller`:
/// the contiguous start run immediately before the call, the call,
/// and the contiguous end run immediately after it.
fn call_windows(module: &MirModule, caller: &str, callee: &str) -> Vec<Vec<String>> {
    let function = find_function(module, caller);
    let symbol = find_function(module, callee)
        .symbol
        .expect("callee has a symbol");
    let mut windows = Vec::new();
    for block in &function.blocks {
        for (index, instruction) in block.instructions.iter().enumerate() {
            let InstructionKind::Call {
                target: CallTarget::Function(found),
                ..
            } = &instruction.kind
            else {
                continue;
            };
            if *found != symbol {
                continue;
            }
            let mut window = Vec::new();
            let mut start = index;
            while start > 0
                && matches!(
                    block.instructions[start - 1].kind,
                    InstructionKind::Borrow { .. } | InstructionKind::BorrowMut { .. }
                )
            {
                start -= 1;
            }
            for marker in &block.instructions[start..index] {
                window.push(local_name(function, &marker.kind));
            }
            window.push(format!("Call({callee})"));
            let mut end = index + 1;
            while end < block.instructions.len()
                && matches!(
                    block.instructions[end].kind,
                    InstructionKind::EndBorrow { .. }
                )
            {
                window.push(local_name(function, &block.instructions[end].kind));
                end += 1;
            }
            windows.push(window);
        }
    }
    windows
}

#[test]
fn fixture_display_call_has_exact_marker_sequence_and_runs_on_both_backends() {
    let source = fs::read_to_string(fixtures_dir().join("valid.yom")).expect("fixture readable");
    // Exact P3.02 sequence: read borrow, exclusive borrow, call,
    // ends in reverse order, and no marker for the `take` argument.
    let module = lowered_module(&source);
    assert_eq!(
        call_windows(&module, "main", "display"),
        vec![vec![
            "Borrow(0,label)".to_owned(),
            "BorrowMut(1,n)".to_owned(),
            "Call(display)".to_owned(),
            "EndBorrow(1,n)".to_owned(),
            "EndBorrow(0,label)".to_owned(),
        ]]
    );
    assert_stdout("display-fixture", &source, "count\ndone\n42\ncount\n");
}

#[test]
fn repeated_reads_forwarded_mut_and_projected_receivers_are_marked() {
    // Repeated shared reads of the same local are each marked.
    let repeated = concat!(
        "fn show_twice(a: string, b: string):\n",
        "    print(a)\n",
        "    print(b)\n",
        "fn main():\n",
        "    let s = \"again\"\n",
        "    show_twice(s, s)\n",
    );
    let module = lowered_module(repeated);
    assert_eq!(
        call_windows(&module, "main", "show_twice"),
        vec![vec![
            "Borrow(0,s)".to_owned(),
            "Borrow(1,s)".to_owned(),
            "Call(show_twice)".to_owned(),
            "EndBorrow(1,s)".to_owned(),
            "EndBorrow(0,s)".to_owned(),
        ]]
    );
    assert_stdout("repeated-reads", repeated, "again\nagain\n");

    // Forwarded `mut` keeps its exclusive marker at every call.
    let forwarded = concat!(
        "fn bump(mut n: int):\n",
        "    n += 1\n",
        "fn outer(mut n: int):\n",
        "    bump(mut n)\n",
        "fn main():\n",
        "    var n = 1\n",
        "    outer(mut n)\n",
        "    print(n)\n",
    );
    let module = lowered_module(forwarded);
    assert_eq!(
        call_windows(&module, "outer", "bump"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );
    assert_eq!(
        call_windows(&module, "main", "outer"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(outer)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );
    assert_stdout("forwarded-mut", forwarded, "2\n");

    // Read and mutating projected receivers are marked by kind.
    let receivers = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn read_it(self) -> int:\n",
        "        return self.n\n",
        "    fn bump(mut self):\n",
        "        self.n += 1\n",
        "struct Outer:\n",
        "    inner: Counter\n",
        "fn main():\n",
        "    var c = Counter { n: 1 }\n",
        "    print(c.read_it())\n",
        "    c.bump()\n",
        "    var o = Outer { inner: Counter { n: 5 } }\n",
        "    o.inner.bump()\n",
        "    print(c.n + o.inner.n)\n",
    );
    let module = lowered_module(receivers);
    assert_eq!(
        call_windows(&module, "main", "read_it"),
        vec![vec![
            "Borrow(0,c)".to_owned(),
            "Call(read_it)".to_owned(),
            "EndBorrow(0,c)".to_owned(),
        ]]
    );
    let bump_windows = call_windows(&module, "main", "bump");
    assert_eq!(bump_windows.len(), 2, "{bump_windows:?}");
    assert_eq!(
        bump_windows[0],
        vec![
            "BorrowMut(0,c)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,c)".to_owned(),
        ]
    );
    assert!(
        bump_windows[1][0].starts_with("BorrowMut(0,")
            && bump_windows[1][1] == "Call(bump)"
            && bump_windows[1][2].starts_with("EndBorrow(0,"),
        "projected receiver window: {:?}",
        bump_windows[1]
    );
    assert_stdout("receivers", receivers, "1\n8\n");
}

#[test]
fn nested_snapshot_and_branch_loop_calls_keep_windows_in_their_blocks() {
    // Completed scalar reads snapshot before the nested exclusive
    // call; the nested call alone carries a marker.
    let nested = concat!(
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
    );
    let module = lowered_module(nested);
    assert_eq!(
        call_windows(&module, "main", "bump"),
        vec![vec![
            "BorrowMut(0,n)".to_owned(),
            "Call(bump)".to_owned(),
            "EndBorrow(0,n)".to_owned(),
        ]]
    );
    // Ordinary scalar reads carry no markers.
    assert_eq!(
        call_windows(&module, "main", "pair"),
        vec![vec!["Call(pair)".to_owned()]]
    );
    assert_stdout("nested-snapshot", nested, "1\n2\n2\n");

    // Calls in loop and branch bodies keep their windows in-block.
    let control = concat!(
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"tick\"\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        show(s)\n",
        "        i += 1\n",
        "    if i == 2:\n",
        "        show(s)\n",
    );
    let module = lowered_module(control);
    let windows = call_windows(&module, "main", "show");
    assert_eq!(windows.len(), 2, "{windows:?}");
    for window in &windows {
        assert_eq!(
            window,
            &vec![
                "Borrow(0,s)".to_owned(),
                "Call(show)".to_owned(),
                "EndBorrow(0,s)".to_owned(),
            ]
        );
    }
    assert_stdout("loop-branch-calls", control, "tick\ntick\ntick\n");
}

#[test]
fn source_holds_and_moved_use_stay_source_diagnostics() {
    // A live exclusive operand still conflicts with a wrapped read
    // of the same root (E2021) before lowering; markers never turn
    // this into a verifier (E9000) failure.
    assert_codes(
        concat!(
            "fn f(mut i: int, x: int):\n",
            "    i += x\n",
            "fn main():\n",
            "    var values = [10, 20]\n",
            "    var i = 0\n",
            "    f(mut i, values[i])\n",
        ),
        "wrapped-read-vs-mut",
        &["E2021"],
    );
    // The P3.04 source shape (`mutate_read(o.inner.text, mut o)`)
    // stays exactly the user-facing E2021 from the source checker:
    // the verifier-only MIR rule must never turn it into E9000, and
    // a build attempt produces no artifact.
    {
        let temp = TempDir::new("source-exclusive-conflict");
        let path = temp.write(
            "program.yom",
            concat!(
                "struct Inner:\n",
                "    text: string\n",
                "struct Outer:\n",
                "    inner: Inner\n",
                "fn mutate_read(s: string, mut o: Outer):\n",
                "    print(s)\n",
                "    o.inner.text = \"changed\"\n",
                "fn main():\n",
                "    var o = Outer { inner: Inner { text: \"hi\" } }\n",
                "    mutate_read(o.inner.text, mut o)\n",
            ),
        );
        let executable = temp.join(&executable_name("program-bin"));
        let outcome = build_file(&path, &executable);
        assert!(outcome.has_errors(), "source conflict must fail the build");
        assert!(outcome.artifact.is_none(), "no artifact on E2021");
        assert!(!executable.exists(), "no executable file on E2021");
        let codes: Vec<String> = outcome
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str().to_owned())
            .collect();
        assert_eq!(codes, vec!["E2021".to_owned()], "source E2021 parity");
        assert!(!outcome.internal, "source E2021 must not be internal E9000");
    }
    // Use after a `take` transfer is still E2001 at source level.
    assert_codes(
        concat!(
            "fn consume(take s: string):\n",
            "    print(s)\n",
            "fn main():\n",
            "    let s = \"gone\"\n",
            "    consume(move s)\n",
            "    print(s)\n",
        ),
        "use-after-take",
        &["E2001"],
    );
}

#[test]
fn valid_projected_read_read_and_mut_calls_run_identically_on_both_backends() {
    // P3.04 positive driver parity: a projected mutating receiver
    // (`o.inner.bump()`, then a fresh read of `o.inner.n`), a
    // projected read receiver (`read_it`), a Read/Read call over
    // the same root (`show(o.inner.text, o)`), and an exclusive
    // call with a scalar sibling (`add_outer(mut o, 4)`) are all
    // valid lowering and must not trip the verifier-only
    // exclusive-alias rule. Interpreter and native stdout agree.
    assert_stdout(
        "exclusive-positive-parity",
        concat!(
            "struct Inner:\n",
            "    n: int\n",
            "    text: string\n",
            "    fn bump(mut self):\n",
            "        self.n += 1\n",
            "    fn read_it(self) -> int:\n",
            "        return self.n\n",
            "struct Outer:\n",
            "    inner: Inner\n",
            "fn show(s: string, o: Outer):\n",
            "    print(s)\n",
            "    print(o.inner.text)\n",
            "fn add_outer(mut o: Outer, amount: int):\n",
            "    o.inner.n += amount\n",
            "fn main():\n",
            "    var o = Outer { inner: Inner { n: 1, text: \"hi\" } }\n",
            "    o.inner.bump()\n",
            "    print(o.inner.n + 1)\n",
            "    print(o.inner.read_it())\n",
            "    show(o.inner.text, o)\n",
            "    print(o.inner.n)\n",
            "    add_outer(mut o, 4)\n",
            "    print(o.inner.n)\n",
        ),
        "3\n2\nhi\nhi\n2\n6\n",
    );
}

#[test]
fn borrowed_returns_stay_source_e2001_and_valid_owned_returns_run_on_both_backends() {
    // P3.05 source parity: every borrowed-return spelling stays
    // exactly the user-facing E2001 from the ownership pass
    // (internal=false, no artifact); the verifier-only MIR escape
    // checks must never turn any of these into E9000.
    let negatives: [(&str, &str); 6] = [
        (
            "borrowed-return-field",
            concat!(
                "struct Box:\n",
                "    text: string\n",
                "fn get(b: Box) -> string:\n",
                "    return b.text\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
        (
            "borrowed-return-index",
            concat!(
                "fn get(xs: [string; 2]) -> string:\n",
                "    return xs[0]\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
        (
            "borrowed-return-read-param",
            concat!(
                "fn id(s: string) -> string:\n",
                "    return s\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
        (
            "borrowed-return-mut-param",
            concat!(
                "fn id(mut s: string) -> string:\n",
                "    return s\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
        (
            "borrowed-return-method-field",
            concat!(
                "struct Box:\n",
                "    text: string\n",
                "    fn get(self) -> string:\n",
                "        return self.text\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
        (
            "borrowed-return-method-self",
            concat!(
                "struct Box:\n",
                "    text: string\n",
                "    fn get(mut self) -> Box:\n",
                "        return self\n",
                "fn main():\n",
                "    print(\"hi\")\n",
            ),
        ),
    ];
    for (label, source) in &negatives {
        assert_borrowed_return_e2001(label, source);
    }

    // Positive parity on both backends: a cloned field, a Copy
    // aggregate projection returned through the lowering Copy, a
    // scalar field, a `take` pass-through, and a void read of a
    // field — the owned-return spellings that stay valid.
    assert_stdout(
        "borrowed-return-positives",
        concat!(
            "struct Box:\n",
            "    text: string\n",
            "    n: int\n",
            "struct Point:\n",
            "    x: int\n",
            "    y: int\n",
            "struct Holder:\n",
            "    p: Point\n",
            "fn cloned_text(b: Box) -> string:\n",
            "    return clone(b.text)\n",
            "fn get_point(h: Holder) -> Point:\n",
            "    return h.p\n",
            "fn get_n(b: Box) -> int:\n",
            "    return b.n\n",
            "fn pass(take s: string) -> string:\n",
            "    return s\n",
            "fn show(b: Box):\n",
            "    print(b.text)\n",
            "fn main():\n",
            "    let b = Box { text: \"hi\", n: 7 }\n",
            "    print(cloned_text(b))\n",
            "    let p = get_point(Holder { p: Point { x: 3, y: 4 } })\n",
            "    print(p.x + p.y)\n",
            "    print(get_n(b))\n",
            "    let owned = \"zz\"\n",
            "    print(pass(move owned))\n",
            "    show(b)\n",
        ),
        "hi\n7\n7\nzz\nhi\n",
    );
}
