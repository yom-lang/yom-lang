//! Stage 6 iteration and scoped borrow tests (ADR-041).

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter, TrapKind};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::check_module;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn pipeline_codes(label: &str, source: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!(
        "yom-iteration-diag-{label}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    fs::write(&path, source).unwrap();
    let outcome = check_file(&path);
    let codes = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect();
    let _ = fs::remove_dir_all(dir);
    codes
}

fn run_parity(label: &str, source: &str) -> String {
    let file = SourceFile::new(SourceId::from_index(0), "iteration.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != yom_diagnostics::Severity::Error),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let mut module =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    yom_hir::monomorphize(&mut module).unwrap();
    let mir = yom_mir::lower_module(&module).unwrap();
    let errors = yom_ownership::validate_module(&mir);
    assert!(errors.is_empty(), "{errors:?}");
    let facts = yom_mir::CollectionFacts::from_checked(&checked.info);
    let verified =
        yom_mir::verify_module_with_facts(&mir, None, &Default::default(), &facts).unwrap();
    let interpreted = Interpreter::new().run_main(&verified);
    assert!(
        matches!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 }),
        "{:?}",
        interpreted
    );
    let dir = std::env::temp_dir().join(format!(
        "yom-iteration-{label}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    let exe = dir.join(if cfg!(windows) { "out.exe" } else { "out" });
    fs::write(&path, source).unwrap();
    let build = build_file(&path, &exe);
    assert!(
        !build.has_errors() && !build.internal,
        "build failed: {:?}",
        build.diagnostics
    );
    let output = Command::new(&exe).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, interpreted.stdout.as_bytes());
    assert!(
        output.stderr.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
    interpreted.stdout
}

#[test]
fn range_for_prints_ascending_values() {
    let source = concat!(
        "fn main():\n",
        "    for i in 0..4:\n",
        "        print(i)\n",
        "    for j in 3..3:\n",
        "        print(99)\n",
        "    let start: u8 = 1\n",
        "    let end: u8 = 4\n",
        "    for k in start..end:\n",
        "        print(k)\n",
        "    for k in 0..end:\n",
        "        print(k)\n",
        "    let low: i8 = -2\n",
        "    let high: i8 = 2\n",
        "    for k in low..high:\n",
        "        print(k)\n",
        "    for k in 3..1:\n",
        "        print(77)\n",
    );
    assert_eq!(
        run_parity("range", source),
        "0\n1\n2\n3\n1\n2\n3\n0\n1\n2\n3\n-2\n-1\n0\n1\n"
    );
}

#[test]
fn range_binding_is_an_owned_copy_value() {
    let source = concat!(
        "fn consume(take n: int) -> int:\n",
        "    return n\n",
        "fn main():\n",
        "    var total = 0\n",
        "    for i in 0..4:\n",
        "        let alias = i\n",
        "        total += consume(move alias)\n",
        "        total += consume(move i)\n",
        "    print(total)\n",
    );
    assert_eq!(run_parity("range_owned", source), "12\n");
}

#[test]
fn list_read_and_mut_iteration_work() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn bump(mut self):\n",
        "        self.n = self.n + 1\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    xs.push(3)\n",
        "    var total = 0\n",
        "    for x in xs:\n",
        "        total = total + x\n",
        "    print(total)\n",
        "    for mut x in xs:\n",
        "        x = x * 2\n",
        "    for x in xs:\n",
        "        print(x)\n",
        "    var cs: List[Counter] = List[Counter]()\n",
        "    cs.push(Counter { n: 5 })\n",
        "    for mut c in cs:\n",
        "        c.bump()\n",
        "    for c in cs:\n",
        "        print(c.n)\n",
    );
    assert_eq!(run_parity("list", source), "6\n2\n4\n6\n6\n");
}

#[test]
fn map_and_set_iteration_work() {
    let source = concat!(
        "fn main():\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    match m.insert(move a, 1):\n",
        "        case Option.Some(v):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    match m.insert(move b, 2):\n",
        "        case Option.Some(v):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    var total = 0\n",
        "    for k in m:\n",
        "        match m.get_copy(k):\n",
        "            case Option.Some(v):\n",
        "                total = total + v\n",
        "            case Option.None:\n",
        "                total = total + 100\n",
        "    print(total)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    let ok1 = s.insert(7)\n",
        "    let ok2 = s.insert(8)\n",
        "    var sum = 0\n",
        "    for x in s:\n",
        "        sum = sum + x\n",
        "    print(sum)\n",
        "    var moved: Set[int] = Set[int]()\n",
        "    let ok3 = moved.insert(3)\n",
        "    for x in move moved:\n",
        "        print(x)\n",
    );
    assert_eq!(run_parity("map_set", source), "0\n0\n3\n15\n3\n");
}

#[test]
fn custom_iterator_move_iteration_works() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "impl Iterator[int] for Counter:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        ensures self.n >= 0\n",
        "        if self.n > 0:\n",
        "            self.n = self.n - 1\n",
        "            return Option.Some(self.n)\n",
        "        return Option.None\n",
        "fn main():\n",
        "    let c = Counter { n: 2 }\n",
        "    for x in move c:\n",
        "        print(x)\n",
        "    print(9)\n",
    );
    assert_eq!(run_parity("iterator", source), "1\n0\n9\n");
}

#[test]
fn consuming_iteration_breaks_cleanly() {
    let source = concat!(
        "fn main():\n",
        "    var words: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    let c = \"c\"\n",
        "    words.push(move a)\n",
        "    words.push(move b)\n",
        "    words.push(move c)\n",
        "    for w in move words:\n",
        "        print(w)\n",
        "        break\n",
        "    print(7)\n",
    );
    assert_eq!(run_parity("break_cleanup", source), "a\n7\n");
}

#[test]
fn mut_writeback_persists_on_return_and_break() {
    let source = concat!(
        "fn bump_first(mut xs: List[int]) -> int:\n",
        "    for mut x in xs:\n",
        "        x += 5\n",
        "        return x\n",
        "    return 0\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    print(bump_first(mut xs))\n",
        "    match xs.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    for mut x in xs:\n",
        "        x = x + 10\n",
        "        break\n",
        "    match xs.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
    );
    assert_eq!(run_parity("writeback_exit", source), "6\n6\n16\n");
}

#[test]
fn iteration_borrow_and_mode_errors_are_diagnosed() {
    let read_loop_push = pipeline_codes(
        "read_loop_push",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        xs.push(x)\n",
        ),
    );
    assert!(
        read_loop_push.iter().any(|code| code == "E2021"),
        "{read_loop_push:?}"
    );

    let mut_loop_read = pipeline_codes(
        "mut_loop_read",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(1)\n",
            "    for mut x in xs:\n",
            "        x += 1\n",
            "        print(xs.len())\n",
        ),
    );
    assert!(
        mut_loop_read.iter().any(|code| code == "E2021"),
        "{mut_loop_read:?}"
    );

    let read_binding_assign = pipeline_codes(
        "read_binding_assign",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(1)\n",
            "    for x in xs:\n",
            "        x = 2\n",
        ),
    );
    assert!(
        read_binding_assign.iter().any(|code| code == "E2004"),
        "{read_binding_assign:?}"
    );

    let set_mut = pipeline_codes(
        "set_mut",
        concat!(
            "fn main():\n",
            "    var s: Set[int] = Set[int]()\n",
            "    for mut x in s:\n",
            "        print(x)\n",
        ),
    );
    assert!(set_mut.iter().any(|code| code == "E2007"), "{set_mut:?}");

    let borrowed_source_temp = pipeline_codes(
        "borrowed_source_temp",
        concat!(
            "fn make() -> List[int]:\n",
            "    return List[int]()\n",
            "fn main():\n",
            "    for x in make():\n",
            "        print(x)\n",
        ),
    );
    assert!(
        borrowed_source_temp.iter().any(|code| code == "E2007"),
        "{borrowed_source_temp:?}"
    );

    let iterator_without_move = pipeline_codes(
        "iterator_without_move",
        concat!(
            "struct Counter:\n",
            "    n: int\n",
            "impl Iterator[int] for Counter:\n",
            "    fn next(mut self) -> Option[int]:\n",
            "        return Option.None\n",
            "fn main():\n",
            "    let c = Counter { n: 1 }\n",
            "    for x in c:\n",
            "        print(x)\n",
        ),
    );
    assert!(
        iterator_without_move.iter().any(|code| code == "E2007"),
        "{iterator_without_move:?}"
    );

    let move_borrowed_element = pipeline_codes(
        "move_borrowed_element",
        concat!(
            "fn consume(take x: int) -> int:\n",
            "    return x\n",
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(1)\n",
            "    for x in xs:\n",
            "        consume(move x)\n",
        ),
    );
    assert!(
        move_borrowed_element.iter().any(|code| code == "E2001"),
        "{move_borrowed_element:?}"
    );
}

#[test]
fn nested_read_loops_are_allowed_and_nested_mut_rejected() {
    let source = concat!(
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    var total = 0\n",
        "    for x in xs:\n",
        "        for y in xs:\n",
        "            total = total + x * y\n",
        "    print(total)\n",
    );
    assert_eq!(run_parity("nested_read", source), "9\n");

    let nested_mut = pipeline_codes(
        "nested_mut",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(1)\n",
            "    for x in xs:\n",
            "        for mut y in xs:\n",
            "            y += 1\n",
        ),
    );
    assert!(
        nested_mut.iter().any(|code| code == "E2021"),
        "{nested_mut:?}"
    );
}

#[test]
fn borrowed_elements_cannot_escape() {
    let stored = pipeline_codes(
        "borrowed_store",
        concat!(
            "fn main():\n",
            "    var words: List[string] = List[string]()\n",
            "    var other: List[string] = List[string]()\n",
            "    let a = \"a\"\n",
            "    words.push(move a)\n",
            "    for w in words:\n",
            "        other.push(move w)\n",
        ),
    );
    assert!(stored.iter().any(|code| code == "E2001"), "{stored:?}");

    let rebound = pipeline_codes(
        "borrowed_rebind",
        concat!(
            "fn main():\n",
            "    var words: List[string] = List[string]()\n",
            "    let a = \"a\"\n",
            "    words.push(move a)\n",
            "    for w in words:\n",
            "        let alias = w\n",
            "        print(alias)\n",
        ),
    );
    assert!(rebound.iter().any(|code| code == "E2001"), "{rebound:?}");

    let returned = pipeline_codes(
        "borrowed_return",
        concat!(
            "fn first(words: List[string]) -> string:\n",
            "    for w in words:\n",
            "        return w\n",
            "    return \"\"\n",
            "fn main():\n",
            "    var words: List[string] = List[string]()\n",
            "    let a = \"a\"\n",
            "    words.push(move a)\n",
            "    print(first(words))\n",
        ),
    );
    assert!(returned.iter().any(|code| code == "E2001"), "{returned:?}");
}

#[test]
fn generic_list_iteration_works() {
    let source = concat!(
        "fn count[T](xs: List[T]) -> int:\n",
        "    var n = 0\n",
        "    for x in xs:\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn main():\n",
        "    var ints: List[int] = List[int]()\n",
        "    ints.push(1)\n",
        "    var texts: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    texts.push(move a)\n",
        "    print(count(ints))\n",
        "    print(count(texts))\n",
    );
    assert_eq!(run_parity("generic_list", source), "1\n1\n");
}

#[test]
fn generic_range_and_iterator_bound_work() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn bump(mut self):\n",
        "        self.n = self.n - 1\n",
        "impl Iterator[int] for Counter:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        if self.n > 0:\n",
        "            self.bump()\n",
        "            return Option.Some(self.n)\n",
        "        return Option.None\n",
        "fn drain[I: Iterator[int]](take it: I) -> int:\n",
        "    var total = 0\n",
        "    for x in move it:\n",
        "        total = total + x\n",
        "    return total\n",
        "fn repeat[T](n: int, value: T) -> int:\n",
        "    var count = 0\n",
        "    for i in 0..n:\n",
        "        count = count + 1\n",
        "    return count\n",
        "fn repeat_byte[T](end: u8, value: T) -> int:\n",
        "    var count = 0\n",
        "    for i in 0..end:\n",
        "        count = count + 1\n",
        "    let start: u8 = 1\n",
        "    for i in start..3:\n",
        "        count = count + 1\n",
        "    return count\n",
        "fn main():\n",
        "    let c = Counter { n: 3 }\n",
        "    print(drain(move c))\n",
        "    print(repeat(4, \"x\"))\n",
        "    print(repeat_byte(2, \"y\"))\n",
    );
    assert_eq!(run_parity("generic_iterator_range", source), "3\n4\n4\n");
}

#[test]
fn consuming_cleanup_happens_at_loop_exit() {
    let source = concat!(
        "struct It:\n",
        "    s: string\n",
        "    n: int\n",
        "impl Iterator[int] for It:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        if self.n > 0:\n",
        "            self.n = self.n - 1\n",
        "            return Option.Some(self.n)\n",
        "        return Option.None\n",
        "fn work():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    xs.push(move a)\n",
        "    xs.push(move b)\n",
        "    let base_list = live_allocations()\n",
        "    for x in move xs:\n",
        "        print(x)\n",
        "        break\n",
        "    print(live_allocations() - base_list)\n",
        "    var it = It { s: \"key\", n: 2 }\n",
        "    let base_it = live_allocations()\n",
        "    for x in move it:\n",
        "        print(x)\n",
        "        break\n",
        "    print(live_allocations() - base_it)\n",
        "fn main():\n",
        "    work()\n",
    );
    let out = run_parity("cleanup_timing", source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out:?}");
    assert_eq!(lines[0], "a");
    assert_eq!(lines[2], "1");
    assert_ne!(lines[1], "0", "{out:?}");
    assert_ne!(lines[3], "0", "{out:?}");
}

#[test]
fn non_copy_collections_and_arrays_round_trip() {
    let source = concat!(
        "fn main():\n",
        "    var words: [string; 2] = [\"a\", \"b\"]\n",
        "    for w in words:\n",
        "        print(w)\n",
        "    for mut w in words:\n",
        "        w = \"x\"\n",
        "    print(words[0])\n",
        "    print(words[1])\n",
        "    var moved: [string; 2] = [\"c\", \"d\"]\n",
        "    let base = live_allocations()\n",
        "    for w in move moved:\n",
        "        print(w)\n",
        "        break\n",
        "    print((live_allocations() - base) < 0)\n",
        "    var m: Map[string, string] = Map[string, string]()\n",
        "    let k1 = \"k1\"\n",
        "    let v1 = \"v1\"\n",
        "    let k2 = \"k2\"\n",
        "    let v2 = \"v2\"\n",
        "    match m.insert(move k1, move v1):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    match m.insert(move k2, move v2):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    let base_map = live_allocations()\n",
        "    var seen = 0\n",
        "    for key in move m:\n",
        "        seen = seen + 1\n",
        "        if seen == 1:\n",
        "            break\n",
        "    print(seen)\n",
        "    print((live_allocations() - base_map) < 0)\n",
        "    var m2: Map[string, int] = Map[string, int]()\n",
        "    let k3 = \"k3\"\n",
        "    match m2.insert(move k3, 5):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "        case Option.None:\n",
        "            print(1)\n",
        "    for mut key in move m2:\n",
        "        key = \"z\"\n",
        "        print(key)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    let r1 = s.insert(1)\n",
        "    let r2 = s.insert(2)\n",
        "    for mut x in move s:\n",
        "        x += 10\n",
        "        print(x)\n",
    );
    let out = run_parity("non_copy_iteration", source);
    assert!(
        out.contains("a\nb\nx\nx\nc\ntrue\n0\n0\n1\ntrue\n1\nz\n"),
        "{out}"
    );
}

#[test]
fn mut_writeback_through_call_and_replacement() {
    let source = concat!(
        "struct Holder:\n",
        "    s: string\n",
        "fn bump(mut n: int):\n",
        "    n = n + 5\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    for mut x in xs:\n",
        "        bump(mut x)\n",
        "    for x in xs:\n",
        "        print(x)\n",
        "    var hs: List[Holder] = List[Holder]()\n",
        "    let h1 = Holder { s: \"a\" }\n",
        "    let h2 = Holder { s: \"b\" }\n",
        "    hs.push(move h1)\n",
        "    hs.push(move h2)\n",
        "    let base = live_allocations()\n",
        "    for mut h in hs:\n",
        "        h = Holder { s: \"new\" }\n",
        "    for h in hs:\n",
        "        print(h.s)\n",
        "    hs.clear()\n",
        "    print((live_allocations() - base) < 0)\n",
        "    var words: List[string] = List[string]()\n",
        "    let c = \"c\"\n",
        "    words.push(move c)\n",
        "    let base2 = live_allocations()\n",
        "    for mut w in words:\n",
        "        w = \"r\"\n",
        "    words.clear()\n",
        "    print(live_allocations() - base2)\n",
    );
    let out = run_parity("writeback_call", source);
    assert_eq!(out, "6\n7\nnew\nnew\ntrue\n-1\n");
}

#[test]
fn result_propagation_inside_loops_cleans_up() {
    let source = concat!(
        "fn risky(n: int) -> Result[int, string]:\n",
        "    if n == 12:\n",
        "        return Result.Err(\"bad\")\n",
        "    return Result.Ok(n)\n",
        "fn apply(mut xs: List[int]) -> Result[int, string]:\n",
        "    for mut x in xs:\n",
        "        x += 10\n",
        "        let y = risky(x)?\n",
        "        print(y)\n",
        "    return Result.Ok(0)\n",
        "fn consume() -> Result[int, string]:\n",
        "    var words: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    words.push(move a)\n",
        "    words.push(move b)\n",
        "    for w in move words:\n",
        "        print(w)\n",
        "        let y = risky(12)?\n",
        "        print(y)\n",
        "    return Result.Ok(1)\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    match apply(mut xs):\n",
        "        case Result.Ok(v):\n",
        "            print(v)\n",
        "        case Result.Err(e):\n",
        "            print(e)\n",
        "    match xs.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    let base = live_allocations()\n",
        "    match consume():\n",
        "        case Result.Ok(v):\n",
        "            print(v)\n",
        "        case Result.Err(e):\n",
        "            print(e)\n",
        "    print(live_allocations() - base)\n",
    );
    let out = run_parity("propagation_loop", source);
    assert_eq!(out, "11\nbad\n11\na\nbad\n0\n");
}

#[test]
fn loop_invariants_check_and_borrow_rules_apply() {
    let source = concat!(
        "fn work(xs: List[int]):\n",
        "    var seen = 0\n",
        "    for x in xs:\n",
        "        invariant seen >= 0\n",
        "        seen += 1\n",
        "    print(seen)\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    work(xs)\n",
    );
    assert_eq!(run_parity("invariants", source), "2\n");

    let invariant_conflict = pipeline_codes(
        "invariant_conflict",
        concat!(
            "fn main():\n",
            "    var xs: [int; 2] = [1, 2]\n",
            "    for mut x in xs:\n",
            "        invariant xs[0] >= 0\n",
            "        x += 1\n",
        ),
    );
    assert!(
        invariant_conflict.iter().any(|code| code == "E2021"),
        "{invariant_conflict:?}"
    );

    let binding_in_invariant = pipeline_codes(
        "binding_in_invariant",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(1)\n",
            "    for x in xs:\n",
            "        invariant x > 0\n",
            "        print(x)\n",
        ),
    );
    assert!(
        binding_in_invariant.iter().any(|code| code == "E2002"),
        "{binding_in_invariant:?}"
    );
}

#[test]
fn generic_arrays_maps_sets_mut_and_invariants_work() {
    let source = concat!(
        "fn count_arr[T](xs: [T; 2]) -> int:\n",
        "    var n = 0\n",
        "    for x in xs:\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn fill[T: Copy](mut xs: [T; 2], value: T):\n",
        "    for mut x in xs:\n",
        "        x = value\n",
        "fn count_map[K: Hashable, V](m: Map[K, V]) -> int:\n",
        "    var n = 0\n",
        "    for k in m:\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn count_set[T: Hashable](s: Set[T]) -> int:\n",
        "    var n = 0\n",
        "    for x in s:\n",
        "        invariant n >= 0\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn take_count[T](take xs: List[T]) -> int:\n",
        "    var n = 0\n",
        "    for x in move xs:\n",
        "        n = n + 1\n",
        "    return n\n",
        "struct Counter:\n",
        "    n: int\n",
        "fn count_concrete(xs: List[Counter]) -> int:\n",
        "    var n = 0\n",
        "    for x in xs:\n",
        "        n = n + 1\n",
        "    return n\n",
        "fn main():\n",
        "    var arr: [int; 2] = [1, 2]\n",
        "    fill(mut arr, 9)\n",
        "    print(arr[0])\n",
        "    print(arr[1])\n",
        "    print(count_arr(arr))\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    let k = \"k\"\n",
        "    match m.insert(move k, 1):\n",
        "        case Option.Some(previous):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    print(count_map(m))\n",
        "    var s: Set[int] = Set[int]()\n",
        "    let a = s.insert(1)\n",
        "    let b = s.insert(2)\n",
        "    print(count_set(s))\n",
        "    var xs: List[string] = List[string]()\n",
        "    let x1 = \"x\"\n",
        "    let x2 = \"y\"\n",
        "    xs.push(move x1)\n",
        "    xs.push(move x2)\n",
        "    print(take_count(move xs))\n",
        "    var cs: List[Counter] = List[Counter]()\n",
        "    let c1 = Counter { n: 1 }\n",
        "    cs.push(c1)\n",
        "    print(count_concrete(cs))\n",
    );
    assert_eq!(
        run_parity("generic_forms", source),
        "9\n9\n2\n0\n1\n2\n2\n1\n"
    );
}

#[test]
fn generic_loop_diagnostics_match_concrete_rules() {
    let escape_push = pipeline_codes(
        "generic_escape_push",
        concat!(
            "fn copy_all[T](xs: List[T], mut out: List[T]) -> int:\n",
            "    for x in xs:\n",
            "        out.push(move x)\n",
            "    return 0\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        escape_push.iter().any(|code| code == "E2001"),
        "{escape_push:?}"
    );

    let escape_let = pipeline_codes(
        "generic_escape_let",
        concat!(
            "fn first[T](xs: List[T], fallback: T) -> T:\n",
            "    for x in xs:\n",
            "        let alias = x\n",
            "        return alias\n",
            "    return fallback\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        escape_let.iter().any(|code| code == "E2001"),
        "{escape_let:?}"
    );

    let escape_return = pipeline_codes(
        "generic_escape_return",
        concat!(
            "fn first[T](xs: List[T], fallback: T) -> T:\n",
            "    for x in xs:\n",
            "        return x\n",
            "    return fallback\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        escape_return.iter().any(|code| code == "E2001"),
        "{escape_return:?}"
    );

    let copy_read = pipeline_codes(
        "generic_copy_read",
        concat!(
            "fn first[T: Copy](xs: List[T], fallback: T) -> T:\n",
            "    for x in xs:\n",
            "        let alias = x\n",
            "        return alias\n",
            "    return fallback\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        !copy_read.iter().any(|code| code.starts_with('E')),
        "{copy_read:?}"
    );

    let conflict_mutation = pipeline_codes(
        "generic_conflict_mutation",
        concat!(
            "fn bad[T](mut xs: List[T]):\n",
            "    for x in xs:\n",
            "        xs.clear()\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        conflict_mutation.iter().any(|code| code == "E2021"),
        "{conflict_mutation:?}"
    );

    let missing_iterator_bound = pipeline_codes(
        "generic_missing_iterator_bound",
        concat!(
            "fn drain[I](take it: I) -> int:\n",
            "    var n = 0\n",
            "    for x in move it:\n",
            "        n = n + 1\n",
            "    return n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        missing_iterator_bound.iter().any(|code| code == "E2030"),
        "{missing_iterator_bound:?}"
    );
}

#[test]
fn iteration_crosses_project_modules_with_generic_templates() {
    let dir = std::env::temp_dir().join(format!(
        "yom-iteration-project-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("iter/src")).unwrap();
    fs::create_dir_all(dir.join("app/src")).unwrap();
    fs::write(
        dir.join("iter/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"iter\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("iter/src/lib.yom"),
        concat!(
            "pub fn double_all(mut xs: List[int]):\n",
            "    for mut x in xs:\n",
            "        invariant true\n",
            "        x += x\n",
            "pub fn drain_count[T](take xs: List[T]) -> int:\n",
            "    var n = 0\n",
            "    for x in move xs:\n",
            "        n = n + 1\n",
            "    return n\n",
            "pub fn total[I: Iterator[int]](take it: I) -> int:\n",
            "    var total = 0\n",
            "    for x in move it:\n",
            "        total = total + x\n",
            "    return total\n",
        ),
    )
    .unwrap();
    fs::write(
        dir.join("app/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\niter = { path = \"../iter\" }\n",
    )
    .unwrap();
    let main = dir.join("app/src/main.yom");
    fs::write(
        &main,
        concat!(
            "import iter\n",
            "struct Counter:\n",
            "    n: int\n",
            "impl Iterator[int] for Counter:\n",
            "    fn next(mut self) -> Option[int]:\n",
            "        if self.n > 0:\n",
            "            self.n = self.n - 1\n",
            "            return Option.Some(self.n)\n",
            "        return Option.None\n",
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(2)\n",
            "    xs.push(3)\n",
            "    iter.double_all(mut xs)\n",
            "    for x in xs:\n",
            "        print(x)\n",
            "    var words: List[string] = List[string]()\n",
            "    let a = \"a\"\n",
            "    let b = \"b\"\n",
            "    words.push(move a)\n",
            "    words.push(move b)\n",
            "    print(iter.drain_count(move words))\n",
            "    let c = Counter { n: 3 }\n",
            "    print(iter.total(move c))\n",
        ),
    )
    .unwrap();
    let exe = dir
        .join("app")
        .join(if cfg!(windows) { "out.exe" } else { "out" });
    let build = build_file(&main, &exe);
    assert!(
        !build.has_errors() && !build.internal,
        "build failed: {:?}",
        build.diagnostics
    );
    let output = Command::new(&exe).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "4\n6\n2\n3\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn iteration_source_binding_and_scope_errors_are_diagnosed() {
    let immutable_source = pipeline_codes(
        "immutable_source",
        concat!(
            "fn main():\n",
            "    let xs: List[int] = List[int]()\n",
            "    for mut x in xs:\n",
            "        x += 1\n",
        ),
    );
    assert!(
        immutable_source.iter().any(|code| code == "E2004"),
        "{immutable_source:?}"
    );

    let read_param_source = pipeline_codes(
        "read_param_source",
        concat!(
            "fn bad(xs: List[int]):\n",
            "    for mut x in xs:\n",
            "        x += 1\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    assert!(
        read_param_source.iter().any(|code| code == "E2004"),
        "{read_param_source:?}"
    );

    let range_mut = pipeline_codes(
        "range_mut",
        "fn main():\n    for mut i in 0..3:\n        print(i)\n",
    );
    assert!(
        range_mut.iter().any(|code| code == "E2007"),
        "{range_mut:?}"
    );

    let range_move = pipeline_codes(
        "range_move",
        "fn main():\n    for i in move 0..3:\n        print(i)\n",
    );
    assert!(
        range_move.iter().any(|code| code == "E2007"),
        "{range_move:?}"
    );

    let range_mismatch = pipeline_codes(
        "range_mismatch",
        concat!(
            "fn main():\n",
            "    let start: u8 = 0\n",
            "    let end: u16 = 3\n",
            "    for i in start..end:\n",
            "        print(i)\n",
        ),
    );
    assert!(
        range_mismatch.iter().any(|code| code == "E2005"),
        "{range_mismatch:?}"
    );

    let map_mut = pipeline_codes(
        "map_mut",
        concat!(
            "fn main():\n",
            "    var m: Map[int, int] = Map[int, int]()\n",
            "    for mut k in m:\n",
            "        print(k)\n",
        ),
    );
    assert!(map_mut.iter().any(|code| code == "E2007"), "{map_mut:?}");

    let not_iterable = pipeline_codes(
        "not_iterable",
        "fn main():\n    for x in 7:\n        print(x)\n",
    );
    assert!(
        not_iterable.iter().any(|code| code == "E2007"),
        "{not_iterable:?}"
    );

    let root_move_in_body = pipeline_codes(
        "root_move_in_body",
        concat!(
            "fn sink(take xs: List[int]):\n",
            "    print(xs.len())\n",
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        sink(move xs)\n",
        ),
    );
    assert!(
        root_move_in_body.iter().any(|code| code == "E2021"),
        "{root_move_in_body:?}"
    );

    let root_assign = pipeline_codes(
        "root_assign",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        xs = List[int]()\n",
        ),
    );
    assert!(
        root_assign.iter().any(|code| code == "E2021"),
        "{root_assign:?}"
    );

    let nested_read_inside_mut = pipeline_codes(
        "nested_read_inside_mut",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for mut x in xs:\n",
            "        for y in xs:\n",
            "            print(y)\n",
        ),
    );
    assert!(
        nested_read_inside_mut.iter().any(|code| code == "E2021"),
        "{nested_read_inside_mut:?}"
    );

    let disjoint_mut_loops = pipeline_codes(
        "disjoint_mut_loops",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    var ys: List[int] = List[int]()\n",
            "    for mut x in xs:\n",
            "        for mut y in ys:\n",
            "            x += y\n",
        ),
    );
    assert!(
        !disjoint_mut_loops.iter().any(|code| code.starts_with('E')),
        "{disjoint_mut_loops:?}"
    );

    let moved_source_use = pipeline_codes(
        "moved_source_use",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in move xs:\n",
            "        print(x)\n",
            "    print(xs.len())\n",
        ),
    );
    assert!(
        moved_source_use.iter().any(|code| code == "E2001"),
        "{moved_source_use:?}"
    );

    let moved_iterator_use = pipeline_codes(
        "moved_iterator_use",
        concat!(
            "struct Counter:\n",
            "    n: int\n",
            "impl Iterator[int] for Counter:\n",
            "    fn next(mut self) -> Option[int]:\n",
            "        return Option.None\n",
            "fn main():\n",
            "    let c = Counter { n: 1 }\n",
            "    for x in move c:\n",
            "        print(x)\n",
            "    for y in move c:\n",
            "        print(y)\n",
        ),
    );
    assert!(
        moved_iterator_use.iter().any(|code| code == "E2001"),
        "{moved_iterator_use:?}"
    );

    let out_of_scope = pipeline_codes(
        "out_of_scope",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    for x in xs:\n",
            "        print(x)\n",
            "    print(x)\n",
        ),
    );
    assert!(
        out_of_scope.iter().any(|code| code == "E2002"),
        "{out_of_scope:?}"
    );

    let shadow_outer = pipeline_codes(
        "shadow_outer",
        concat!(
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(3)\n",
            "    let x = 9\n",
            "    for x in xs:\n",
            "        print(x)\n",
            "    print(x)\n",
        ),
    );
    assert!(
        !shadow_outer.iter().any(|code| code.starts_with('E')),
        "{shadow_outer:?}"
    );
}

#[test]
fn borrowed_element_moves_and_escapes_are_rejected_while_reads_work() {
    let source = concat!(
        "struct Holder:\n",
        "    s: string\n",
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    var words: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    words.push(move a)\n",
        "    for w in words:\n",
        "        show(w)\n",
        "        let copied = clone(w)\n",
        "        print(copied)\n",
        "    var nums: List[int] = List[int]()\n",
        "    nums.push(4)\n",
        "    var sum = 0\n",
        "    for n in nums:\n",
        "        let alias = n\n",
        "        sum = sum + alias\n",
        "    print(sum)\n",
    );
    assert_eq!(run_parity("reads", source), "a\na\n4\n");

    let failures: &[(&str, &str, &str)] = &[
        (
            "store_struct",
            concat!(
                "struct Holder:\n",
                "    s: string\n",
                "fn main():\n",
                "    var words: List[string] = List[string]()\n",
                "    let a = \"a\"\n",
                "    words.push(move a)\n",
                "    for w in words:\n",
                "        let h = Holder { s: w }\n",
                "        print(h.s)\n",
            ),
            "E2001",
        ),
        (
            "rebind_outer",
            concat!(
                "fn main():\n",
                "    var words: List[string] = List[string]()\n",
                "    let a = \"a\"\n",
                "    words.push(move a)\n",
                "    var alias = \"z\"\n",
                "    for w in words:\n",
                "        alias = w\n",
                "    print(alias)\n",
            ),
            "E2001",
        ),
        (
            "mutate_read_field",
            concat!(
                "struct Counter:\n",
                "    n: int\n",
                "    fn bump(mut self):\n",
                "        self.n = self.n + 1\n",
                "fn main():\n",
                "    var cs: List[Counter] = List[Counter]()\n",
                "    let c = Counter { n: 1 }\n",
                "    cs.push(c)\n",
                "    for c in cs:\n",
                "        c.bump()\n",
            ),
            "E2004",
        ),
        (
            "mutate_read_assign_field",
            concat!(
                "struct Counter:\n",
                "    n: int\n",
                "fn main():\n",
                "    var cs: List[Counter] = List[Counter]()\n",
                "    let c = Counter { n: 1 }\n",
                "    cs.push(c)\n",
                "    for c in cs:\n",
                "        c.n = 2\n",
            ),
            "E2004",
        ),
        (
            "move_mut_binding",
            concat!(
                "fn consume(take s: string) -> int:\n",
                "    return 0\n",
                "fn main():\n",
                "    var words: List[string] = List[string]()\n",
                "    let a = \"a\"\n",
                "    words.push(move a)\n",
                "    for mut w in words:\n",
                "        consume(move w)\n",
            ),
            "E2001",
        ),
    ];
    for (label, source, code) in failures {
        let codes = pipeline_codes(label, source);
        assert!(
            codes.iter().any(|found| found == code),
            "{label}: {codes:?}"
        );
    }
}

fn assert_invariant_trap(label: &str, source: &str) {
    let file = SourceFile::new(SourceId::from_index(0), "iteration.yom", source);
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
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let mut module =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    yom_hir::monomorphize(&mut module).unwrap();
    let mir = yom_mir::lower_module(&module).unwrap();
    let errors = yom_ownership::validate_module(&mir);
    assert!(errors.is_empty(), "{errors:?}");
    let facts = yom_mir::CollectionFacts::from_checked(&checked.info);
    let verified =
        yom_mir::verify_module_with_facts(&mir, None, &Default::default(), &facts).unwrap();
    let interpreted = Interpreter::new().run_main(&verified);
    match interpreted.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::InvariantFailed,
            ..
        } => {}
        other => panic!("{label}: expected invariant trap, got {other:?}"),
    }
    let dir = std::env::temp_dir().join(format!(
        "yom-iteration-trap-{label}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    let exe = dir.join(if cfg!(windows) { "out.exe" } else { "out" });
    fs::write(&path, source).unwrap();
    let build = build_file(&path, &exe);
    assert!(
        !build.has_errors() && !build.internal,
        "build failed: {:?}",
        build.diagnostics
    );
    let output = Command::new(&exe).output().unwrap();
    assert_ne!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invariant failed"),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn loop_invariants_trap_at_entry_back_edge_and_exit() {
    assert_invariant_trap(
        "entry",
        concat!(
            "fn main():\n",
            "    for i in 0..2:\n",
            "        invariant false\n",
            "        print(i)\n",
        ),
    );
    assert_invariant_trap(
        "back_edge",
        concat!(
            "fn main():\n",
            "    var count = 0\n",
            "    for i in 0..3:\n",
            "        invariant count < 2\n",
            "        count += 1\n",
        ),
    );
    assert_invariant_trap(
        "exit",
        concat!(
            "fn main():\n",
            "    var count = 0\n",
            "    for i in 0..3:\n",
            "        invariant count == 0\n",
            "        count += 1\n",
            "        break\n",
        ),
    );
}

#[test]
fn map_and_set_iteration_handles_growth_and_cleanup() {
    let source = concat!(
        "fn work():\n",
        "    var m: Map[int, string] = Map[int, string]()\n",
        "    var i = 0\n",
        "    while i < 24:\n",
        "        let value = \"value\"\n",
        "        match m.insert(i, move value):\n",
        "            case Option.Some(previous):\n",
        "                print(previous)\n",
        "            case Option.None:\n",
        "                print(0)\n",
        "        i += 1\n",
        "    var keys = 0\n",
        "    var total = 0\n",
        "    for k in m:\n",
        "        keys += 1\n",
        "        total += k\n",
        "    print(keys)\n",
        "    print(total)\n",
        "    for k in move m:\n",
        "        total += k\n",
        "    print(total)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    var j = 0\n",
        "    while j < 20:\n",
        "        let inserted = s.insert(j * 3)\n",
        "        j += 1\n",
        "    var seen = 0\n",
        "    for x in move s:\n",
        "        seen += x\n",
        "    print(seen)\n",
        "fn main():\n",
        "    let baseline = live_allocations()\n",
        "    work()\n",
        "    print(live_allocations() - baseline)\n",
    );
    let out = run_parity("map_set_growth", source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 29, "{out:?}");
    assert!(lines[..24].iter().all(|line| *line == "0"), "{out:?}");
    assert_eq!(&lines[24..], &["24", "276", "552", "570", "0"], "{out:?}");
}

#[test]
fn array_and_move_iteration_work() {
    let source = concat!(
        "fn make_words() -> List[string]:\n",
        "    var xs: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    xs.push(move a)\n",
        "    return xs\n",
        "fn main():\n",
        "    var values: [int; 3] = [1, 2, 3]\n",
        "    for mut x in values:\n",
        "        x += 10\n",
        "    for x in values:\n",
        "        print(x)\n",
        "    var words: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    let b = \"b\"\n",
        "    words.push(move a)\n",
        "    words.push(move b)\n",
        "    for w in move words:\n",
        "        print(w)\n",
        "    for w in move make_words():\n",
        "        print(w)\n",
        "    for x in move [7, 8]:\n",
        "        print(x)\n",
    );
    assert_eq!(
        run_parity("array_move", source),
        "11\n12\n13\na\nb\na\n7\n8\n"
    );
}

#[test]
fn mutable_loop_binding_allows_field_store_and_projected_receiver() {
    let source = concat!(
        "struct Inner:\n",
        "    n: int\n",
        "    fn bump(mut self):\n",
        "        self.n = self.n + 1\n",
        "struct Holder:\n",
        "    inner: Inner\n",
        "    tag: string\n",
        "    count: int\n",
        "fn main():\n",
        "    var hs: List[Holder] = List[Holder]()\n",
        "    let first = Holder { inner: Inner { n: 1 }, tag: \"x\", count: 0 }\n",
        "    hs.push(move first)\n",
        "    for mut h in hs:\n",
        "        h.inner.bump()\n",
        "        h.count = h.count + 2\n",
        "    for h in hs:\n",
        "        print(h.inner.n)\n",
        "        print(h.count)\n",
    );
    assert_eq!(run_parity("mut_loop_field", source), "2\n2\n");
}

#[test]
fn read_loop_buffer_push_is_rejected_while_mut_and_owned_buffers_execute() {
    let direct = pipeline_codes(
        "read_loop_buffer_push",
        concat!(
            "fn main():\n",
            "    var buffers: [buffer; 1] = [buffer_new()]\n",
            "    for b in buffers:\n",
            "        buffer_push(b, 1)\n",
        ),
    );
    assert!(direct.iter().any(|code| code == "E2004"), "{direct:?}");

    let projected = pipeline_codes(
        "read_loop_projected_buffer_push",
        concat!(
            "struct Holder:\n",
            "    buf: buffer\n",
            "fn main():\n",
            "    var holders: [Holder; 1] = [Holder { buf: buffer_new() }]\n",
            "    for h in holders:\n",
            "        buffer_push(h.buf, 1)\n",
        ),
    );
    assert!(
        projected.iter().any(|code| code == "E2004"),
        "{projected:?}"
    );

    let positive = concat!(
        "fn main():\n",
        "    var buffers: [buffer; 1] = [buffer_new()]\n",
        "    for mut b in buffers:\n",
        "        buffer_push(b, 1)\n",
        "    print(buffer_len(buffers[0]))\n",
        "    let owned = buffer_new()\n",
        "    buffer_push(owned, 65)\n",
        "    print(buffer_len(owned))\n",
    );
    assert_eq!(run_parity("mut_owned_buffer_push", positive), "1\n1\n");
}

#[test]
fn returning_a_copy_aggregate_from_a_read_loop_snapshots_an_owned_value() {
    let source = concat!(
        "struct Pair:\n",
        "    a: int\n",
        "    b: int\n",
        "fn first(xs: List[Pair]) -> Pair:\n",
        "    for x in xs:\n",
        "        return x\n",
        "    return Pair { a: 0, b: 0 }\n",
        "fn main():\n",
        "    var xs: List[Pair] = List[Pair]()\n",
        "    xs.push(Pair { a: 4, b: 5 })\n",
        "    let picked = first(xs)\n",
        "    print(picked.a)\n",
        "    print(picked.b)\n",
    );
    assert_eq!(run_parity("copy_aggregate_return", source), "4\n5\n");
}

#[test]
fn unreachable_mut_loops_verify_and_execute() {
    let source = concat!(
        "fn dead_after_return():\n",
        "    return\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        x += 1\n",
        "fn dead_after_break():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        break\n",
        "        var ys: List[int] = List[int]()\n",
        "        for mut y in ys:\n",
        "            y += 2\n",
        "fn dead_after_continue():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        continue\n",
        "        var ys: List[int] = List[int]()\n",
        "        for mut y in ys:\n",
        "            y += 3\n",
        "fn main():\n",
        "    dead_after_return()\n",
        "    dead_after_break()\n",
        "    dead_after_continue()\n",
        "    print(0)\n",
    );
    assert_eq!(run_parity("unreachable_mut_loops", source), "0\n");
}

#[test]
fn unreachable_enclosing_mut_loop_binding_updates_execute() {
    let source = concat!(
        "fn dead_after_break():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        break\n",
        "        x += 1\n",
        "fn dead_after_continue():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        continue\n",
        "        x += 2\n",
        "fn dead_after_return() -> int:\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        return 7\n",
        "        x += 3\n",
        "    return 0\n",
        "fn dead_after_if_exit(flag: bool):\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        if flag:\n",
        "            break\n",
        "        else:\n",
        "            break\n",
        "        x += 4\n",
        "fn dead_nested_bindings():\n",
        "    var xs: List[int] = List[int]()\n",
        "    var ys: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        for mut y in ys:\n",
        "            break\n",
        "            x += 1\n",
        "            y += 2\n",
        "fn main():\n",
        "    dead_after_break()\n",
        "    dead_after_continue()\n",
        "    print(dead_after_return())\n",
        "    dead_after_if_exit(true)\n",
        "    dead_nested_bindings()\n",
        "    print(0)\n",
    );
    assert_eq!(
        run_parity("unreachable_enclosing_mut_binding", source),
        "7\n0\n"
    );
}

#[test]
fn mut_loop_conditional_and_match_arm_returns_execute() {
    let conditional = concat!(
        "fn pick(mut xs: List[int]) -> int:\n",
        "    for mut x in xs:\n",
        "        if x < 0:\n",
        "            return -1\n",
        "        x = x + 10\n",
        "        return x\n",
        "    return 0\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(-5)\n",
        "    print(pick(mut xs))\n",
        "    var ys: List[int] = List[int]()\n",
        "    ys.push(5)\n",
        "    print(pick(mut ys))\n",
        "    match ys.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
    );
    assert_eq!(
        run_parity("mut_loop_conditional_return", conditional),
        "-1\n15\n15\n"
    );

    let matched = concat!(
        "fn pick_match(mut xs: List[int], choice: Option[int]) -> int:\n",
        "    for mut x in xs:\n",
        "        match choice:\n",
        "            case Option.Some(v):\n",
        "                x = x + v\n",
        "                return x\n",
        "            case Option.None:\n",
        "                x = x + 10\n",
        "                return x\n",
        "    return 0\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    let choice: Option[int] = Option.Some(5)\n",
        "    print(pick_match(mut xs, choice))\n",
        "    match xs.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
    );
    assert_eq!(run_parity("mut_loop_match_return", matched), "6\n6\n");
}
