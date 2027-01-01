//! Stage 5 collection tests (ADR-040).

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

use yom_diagnostics::Severity;
use yom_driver::build_file;
use yom_lexer::lex;
use yom_mir::{ExecutionOutcome, Interpreter};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
use yom_types::{TypeCheckResult, check_module};

fn checked(source: &str) -> TypeCheckResult {
    let file = SourceFile::new(SourceId::from_index(0), "collection.yom", source);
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
    check_module(&parsed.module, &resolved.resolution)
}

fn codes(result: &TypeCheckResult) -> Vec<String> {
    result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

fn run_parity(label: &str, source: &str) -> String {
    let file = SourceFile::new(SourceId::from_index(0), "collection.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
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

    let dir = std::env::temp_dir().join(format!("yom-collections-{label}-{}", std::process::id()));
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
fn list_of_ints_supports_growth_indexing_and_removal() {
    let source = concat!(
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    print(xs.len())\n",
        "    print(xs.is_empty())\n",
        "    xs.push(1)\n",
        "    xs.push(2)\n",
        "    xs.push(3)\n",
        "    xs.push(4)\n",
        "    print(xs.len())\n",
        "    print(xs.is_empty())\n",
        "    print(xs.contains(3))\n",
        "    print(xs.contains(9))\n",
        "    match xs.pop():\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match xs.get_copy(0):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    print(xs.set_copy(0, 7))\n",
        "    print(xs.insert(1, 8))\n",
        "    print(xs.insert(99, 8))\n",
        "    match xs.remove_at(1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match xs.remove_at(99):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    print(xs.len())\n",
        "    xs.clear()\n",
        "    print(xs.len())\n",
        "    print(xs.is_empty())\n",
    );
    let expected = "0\ntrue\n4\nfalse\ntrue\nfalse\n4\n1\ntrue\ntrue\nfalse\n8\n-1\n3\n0\ntrue\n";
    assert_eq!(run_parity("list_ints", source), expected);
}

#[test]
fn list_of_strings_moves_and_compares_without_implicit_clone() {
    let source = concat!(
        "fn main():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let one = \"one\"\n",
        "    xs.push(move one)\n",
        "    let two = \"two\"\n",
        "    xs.push(move two)\n",
        "    print(xs.len())\n",
        "    print(xs.contains(\"one\"))\n",
        "    print(xs.contains(\"absent\"))\n",
        "    match xs.pop():\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    let three = \"three\"\n",
        "    print(xs.insert(0, move three))\n",
        "    match xs.remove_at(1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
    );
    let result = checked(source);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
}

#[test]
fn list_of_strings_runs_with_equality_and_cleanup() {
    let source = concat!(
        "fn churn():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let one = \"one\"\n",
        "    xs.push(move one)\n",
        "    let two = \"two\"\n",
        "    xs.push(move two)\n",
        "    print(xs.len())\n",
        "    print(xs.contains(\"one\"))\n",
        "    print(xs.contains(\"absent\"))\n",
        "    match xs.pop():\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    let three = \"three\"\n",
        "    print(xs.insert(0, move three))\n",
        "    match xs.remove_at(1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
        "fn main():\n",
        "    churn()\n",
        "    print(\"done\")\n",
    );
    assert_eq!(
        run_parity("list_strings", source),
        "2\ntrue\nfalse\ntwo\ntrue\none\ndone\n"
    );
}

#[test]
fn map_string_int_supports_insert_replace_remove_and_clear() {
    let source = concat!(
        "fn main():\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    print(m.len())\n",
        "    print(m.is_empty())\n",
        "    let a = \"a\"\n",
        "    match m.insert(move a, 1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    let b = \"b\"\n",
        "    match m.insert(move b, 2):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    print(m.len())\n",
        "    print(m.contains_key(\"a\"))\n",
        "    print(m.contains_key(\"z\"))\n",
        "    match m.get_copy(\"b\"):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    let c = \"a\"\n",
        "    match m.insert(move c, 10):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    match m.get_copy(\"a\"):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    let d = \"b\"\n",
        "    match m.remove(move d):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    print(m.len())\n",
        "    print(m.contains_key(\"b\"))\n",
        "    m.clear()\n",
        "    print(m.len())\n",
        "    print(m.is_empty())\n",
    );
    assert_eq!(
        run_parity("map_ints", source),
        "0\ntrue\n0\n0\n2\ntrue\nfalse\n2\n1\n10\n2\n1\nfalse\n0\ntrue\n"
    );
}

#[test]
fn set_int_and_string_handle_duplicates_and_removal() {
    let source = concat!(
        "fn main():\n",
        "    var s: Set[int] = Set[int]()\n",
        "    print(s.len())\n",
        "    print(s.insert(1))\n",
        "    print(s.insert(2))\n",
        "    print(s.insert(2))\n",
        "    print(s.len())\n",
        "    print(s.contains(1))\n",
        "    print(s.contains(9))\n",
        "    match s.remove(2):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match s.remove(2):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    print(s.len())\n",
        "    var names: Set[string] = Set[string]()\n",
        "    let a = \"alpha\"\n",
        "    print(names.insert(move a))\n",
        "    print(names.contains(\"alpha\"))\n",
        "    let dup = \"alpha\"\n",
        "    print(names.insert(move dup))\n",
        "    let removed = \"alpha\"\n",
        "    match names.remove(move removed):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    print(names.len())\n",
    );
    assert_eq!(
        run_parity("set_ints_strings", source),
        "0\ntrue\ntrue\nfalse\n2\ntrue\nfalse\n2\n-1\n1\ntrue\ntrue\nfalse\nalpha\n0\n"
    );
}

#[test]
fn map_with_copy_struct_key_uses_hashing_and_equality_callbacks() {
    let source = concat!(
        "struct Key:\n",
        "    n: int\n",
        "impl Equatable for Key:\n",
        "    fn equals(self, other: Key) -> bool:\n",
        "        return self.n == other.n\n",
        "impl Hashable for Key:\n",
        "    fn hash(self) -> int:\n",
        "        return self.n\n",
        "fn main():\n",
        "    var m: Map[Key, int] = Map[Key, int]()\n",
        "    match m.insert(Key { n: 5 }, 42):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    print(m.len())\n",
        "    let lookup = Key { n: 5 }\n",
        "    print(m.contains_key(lookup))\n",
        "    match m.get_copy(lookup):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    let missing = Key { n: 9 }\n",
        "    print(m.contains_key(missing))\n",
        "    match m.insert(Key { n: 5 }, 7):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    match m.get_copy(lookup):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    let remove_key = Key { n: 5 }\n",
        "    match m.remove(remove_key):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    print(m.len())\n",
    );
    assert_eq!(
        run_parity("map_struct_key", source),
        "0\n1\ntrue\n42\nfalse\n42\n7\n7\n0\n"
    );
}

#[test]
fn map_of_strings_moves_values_and_cleans_up() {
    let source = concat!(
        "fn churn():\n",
        "    var m: Map[string, string] = Map[string, string]()\n",
        "    let k1 = \"k1\"\n",
        "    let v1 = \"v1\"\n",
        "    match m.insert(move k1, move v1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    let k2 = \"k2\"\n",
        "    let v2 = \"v2\"\n",
        "    match m.insert(move k2, move v2):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    let replace_k = \"k1\"\n",
        "    let replace_v = \"new\"\n",
        "    match m.insert(move replace_k, move replace_v):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    let remove_k = \"k2\"\n",
        "    match m.remove(move remove_k):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    print(m.len())\n",
        "fn main():\n",
        "    churn()\n",
        "    print(\"done\")\n",
    );
    assert_eq!(
        run_parity("map_strings", source),
        "none\nnone\nv1\nv2\n1\ndone\n"
    );
}

#[test]
fn collection_key_bounds_are_diagnosed() {
    let float_key = checked(concat!(
        "fn main():\n",
        "    var m: Map[float, int] = Map[float, int]()\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&float_key).contains(&"E2030".to_owned()),
        "{:?}",
        float_key.diagnostics
    );

    let set_missing = checked(concat!(
        "struct Plain:\n",
        "    n: int\n",
        "fn main():\n",
        "    var s: Set[Plain] = Set[Plain]()\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&set_missing).contains(&"E2030".to_owned()),
        "{:?}",
        set_missing.diagnostics
    );

    let incomplete = checked(concat!(
        "struct Half:\n",
        "    n: int\n",
        "impl Hashable for Half:\n",
        "    fn hash(self) -> int:\n",
        "        return self.n\n",
        "fn main():\n",
        "    var m: Map[Half, int] = Map[Half, int]()\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&incomplete).contains(&"E2029".to_owned()),
        "{:?}",
        incomplete.diagnostics
    );
}

#[test]
fn generic_list_helpers_work_for_copy_and_owned_elements() {
    let source = concat!(
        "fn push_two[T](mut xs: List[T], take first: T, take second: T):\n",
        "    xs.push(move first)\n",
        "    xs.push(move second)\n",
        "fn summary[T](xs: List[T]) -> int:\n",
        "    return xs.len()\n",
        "fn take_last[T](mut xs: List[T]) -> Option[T]:\n",
        "    return xs.pop()\n",
        "fn main():\n",
        "    var ints: List[int] = List[int]()\n",
        "    var a = 1\n",
        "    var b = 2\n",
        "    push_two(mut ints, move a, move b)\n",
        "    print(summary(ints))\n",
        "    match take_last(mut ints):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var texts: List[string] = List[string]()\n",
        "    var one = \"one\"\n",
        "    var two = \"two\"\n",
        "    push_two(mut texts, move one, move two)\n",
        "    print(summary(texts))\n",
        "    match take_last(mut texts):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
    );
    assert_eq!(run_parity("generic_list_helpers", source), "2\n2\n2\ntwo\n");
}

#[test]
fn generic_copy_bound_and_equatable_list_helpers_work() {
    let source = concat!(
        "fn add_copy[T: Copy](mut xs: List[T], value: T):\n",
        "    xs.push(value)\n",
        "fn contains_value[T: Equatable](xs: List[T], value: T) -> bool:\n",
        "    return xs.contains(value)\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    var value = 7\n",
        "    add_copy(mut xs, value)\n",
        "    print(xs.len())\n",
        "    print(contains_value(xs, 7))\n",
        "    print(contains_value(xs, 9))\n",
    );
    assert_eq!(
        run_parity("generic_list_bounds", source),
        "1\ntrue\nfalse\n"
    );
}

#[test]
fn generic_map_and_set_helpers_work_for_copy_and_owned_keys() {
    let source = concat!(
        "fn map_put[K: Hashable, V](mut m: Map[K, V], take key: K, take value: V) -> bool:\n",
        "    match m.insert(move key, move value):\n",
        "        case Option.Some(previous):\n",
        "            return false\n",
        "        case Option.None:\n",
        "            return true\n",
        "fn map_has[K: Hashable, V](m: Map[K, V], key: K) -> bool:\n",
        "    return m.contains_key(key)\n",
        "fn map_get[K: Hashable, V: Copy](m: Map[K, V], key: K) -> Option[V]:\n",
        "    return m.get_copy(key)\n",
        "fn map_count[K: Hashable, V](m: Map[K, V]) -> int:\n",
        "    return m.len()\n",
        "fn set_add[K: Hashable](mut s: Set[K], take value: K) -> bool:\n",
        "    return s.insert(move value)\n",
        "fn set_has[K: Hashable](s: Set[K], value: K) -> bool:\n",
        "    return s.contains(value)\n",
        "fn set_remove[K: Hashable](mut s: Set[K], take value: K) -> Option[K]:\n",
        "    return s.remove(move value)\n",
        "fn main():\n",
        "    var m: Map[int, int] = Map[int, int]()\n",
        "    var k1 = 1\n",
        "    var v1 = 10\n",
        "    print(map_put(mut m, move k1, move v1))\n",
        "    var k2 = 2\n",
        "    var v2 = 20\n",
        "    print(map_put(mut m, move k2, move v2))\n",
        "    var k3 = 1\n",
        "    var v3 = 11\n",
        "    print(map_put(mut m, move k3, move v3))\n",
        "    print(map_count(m))\n",
        "    print(map_has(m, 1))\n",
        "    print(map_has(m, 9))\n",
        "    match map_get(m, 1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var texts: Map[string, string] = Map[string, string]()\n",
        "    var sk = \"alpha\"\n",
        "    var sv = \"one\"\n",
        "    print(map_put(mut texts, move sk, move sv))\n",
        "    var sk2 = \"alpha\"\n",
        "    var sv2 = \"two\"\n",
        "    print(map_put(mut texts, move sk2, move sv2))\n",
        "    print(map_count(texts))\n",
        "    print(map_has(texts, \"alpha\"))\n",
        "    var mixed: Map[int, string] = Map[int, string]()\n",
        "    var mixed_key = 5\n",
        "    var mixed_value = \"five\"\n",
        "    print(map_put(mut mixed, move mixed_key, move mixed_value))\n",
        "    print(map_has(mixed, 5))\n",
        "    match mixed.remove(5):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
        "    var ints: Set[int] = Set[int]()\n",
        "    var a = 4\n",
        "    print(set_add(mut ints, move a))\n",
        "    var b = 4\n",
        "    print(set_add(mut ints, move b))\n",
        "    print(set_has(ints, 4))\n",
        "    var c = 4\n",
        "    match set_remove(mut ints, move c):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var names: Set[string] = Set[string]()\n",
        "    var n = \"ada\"\n",
        "    print(set_add(mut names, move n))\n",
        "    print(set_has(names, \"ada\"))\n",
        "    var gone = \"ada\"\n",
        "    match set_remove(mut names, move gone):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(\"none\")\n",
        "    print(names.is_empty())\n",
    );
    assert_eq!(
        run_parity("generic_map_set_helpers", source),
        "true\ntrue\nfalse\n2\ntrue\nfalse\n11\ntrue\nfalse\n1\ntrue\ntrue\ntrue\nfive\ntrue\nfalse\ntrue\n4\ntrue\ntrue\nada\ntrue\n"
    );
}

#[test]
fn generic_collection_callbacks_resolve_user_protocol_impls() {
    let source = concat!(
        "struct Key:\n",
        "    n: int\n",
        "impl Equatable for Key:\n",
        "    fn equals(self, other: Key) -> bool:\n",
        "        return self.n == other.n\n",
        "impl Hashable for Key:\n",
        "    fn hash(self) -> int:\n",
        "        return self.n\n",
        "fn map_put[K: Hashable, V](mut m: Map[K, V], take key: K, take value: V) -> bool:\n",
        "    match m.insert(move key, move value):\n",
        "        case Option.Some(previous):\n",
        "            return false\n",
        "        case Option.None:\n",
        "            return true\n",
        "fn map_has[K: Hashable, V](m: Map[K, V], key: K) -> bool:\n",
        "    return m.contains_key(key)\n",
        "fn map_count[K: Hashable, V](m: Map[K, V]) -> int:\n",
        "    return m.len()\n",
        "fn list_has[T: Equatable](xs: List[T], value: T) -> bool:\n",
        "    return xs.contains(value)\n",
        "fn main():\n",
        "    var m: Map[Key, int] = Map[Key, int]()\n",
        "    var first = Key { n: 5 }\n",
        "    var value = 42\n",
        "    print(map_put(mut m, move first, move value))\n",
        "    let lookup = Key { n: 5 }\n",
        "    print(map_has(m, lookup))\n",
        "    print(map_count(m))\n",
        "    let missing = Key { n: 9 }\n",
        "    print(map_has(m, missing))\n",
        "    var duplicate = Key { n: 5 }\n",
        "    var next = 7\n",
        "    print(map_put(mut m, move duplicate, move next))\n",
        "    print(map_count(m))\n",
        "    var xs: List[Key] = List[Key]()\n",
        "    var item = Key { n: 8 }\n",
        "    xs.push(item)\n",
        "    print(list_has(xs, lookup))\n",
        "    let present = Key { n: 8 }\n",
        "    print(list_has(xs, present))\n",
    );
    assert_eq!(
        run_parity("generic_collection_user_callbacks", source),
        "true\ntrue\n1\nfalse\nfalse\n1\nfalse\ntrue\n"
    );
}

#[test]
fn generic_collection_parameters_forward_and_return() {
    let source = concat!(
        "fn pass_list[T](take xs: List[T]) -> List[T]:\n",
        "    return xs\n",
        "fn pass_map[K: Hashable, V](take m: Map[K, V]) -> Map[K, V]:\n",
        "    return m\n",
        "fn pass_set[T: Hashable](take s: Set[T]) -> Set[T]:\n",
        "    return s\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    let returned_list = pass_list(move xs)\n",
        "    print(returned_list.len())\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    let key = \"k\"\n",
        "    match m.insert(move key, 9):\n",
        "        case Option.Some(previous):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(1)\n",
        "    let returned_map = pass_map(move m)\n",
        "    print(returned_map.contains_key(\"k\"))\n",
        "    var s: Set[int] = Set[int]()\n",
        "    print(s.insert(4))\n",
        "    let returned_set = pass_set(move s)\n",
        "    print(returned_set.contains(4))\n",
    );
    assert_eq!(
        run_parity("generic_collection_forwarding", source),
        "1\n1\ntrue\ntrue\ntrue\n"
    );
}

#[test]
fn generic_collection_struct_key_uses_generic_hashable_impl() {
    let source = concat!(
        "struct Box[T]:\n",
        "    value: T\n",
        "impl[T: Equatable] Equatable for Box[T]:\n",
        "    fn equals(self, other: Box[T]) -> bool:\n",
        "        return self.value.equals(other.value)\n",
        "impl[T: Hashable] Hashable for Box[T]:\n",
        "    fn hash(self) -> int:\n",
        "        return self.value.hash()\n",
        "fn map_put[K: Hashable, V](mut m: Map[K, V], take key: K, take value: V) -> bool:\n",
        "    match m.insert(move key, move value):\n",
        "        case Option.Some(previous):\n",
        "            return false\n",
        "        case Option.None:\n",
        "            return true\n",
        "fn map_has[K: Hashable, V](m: Map[K, V], key: K) -> bool:\n",
        "    return m.contains_key(key)\n",
        "fn main():\n",
        "    var m: Map[Box[int], int] = Map[Box[int], int]()\n",
        "    var key = Box { value: 3 }\n",
        "    var value = 30\n",
        "    print(map_put(mut m, move key, move value))\n",
        "    print(map_has(m, Box { value: 3 }))\n",
        "    print(map_has(m, Box { value: 4 }))\n",
    );
    assert_eq!(
        run_parity("generic_collection_generic_key", source),
        "true\ntrue\nfalse\n"
    );
}

#[test]
fn generic_collection_constructors_infer_from_expected_type() {
    let source = concat!(
        "fn empty_list[T]() -> List[T]:\n",
        "    let xs: List[T] = List()\n",
        "    return xs\n",
        "fn empty_map[K: Hashable, V]() -> Map[K, V]:\n",
        "    let m: Map[K, V] = Map()\n",
        "    return m\n",
        "fn empty_set[T: Hashable]() -> Set[T]:\n",
        "    let s: Set[T] = Set()\n",
        "    return s\n",
        "fn singleton[T](take value: T) -> List[T]:\n",
        "    var xs = List[T]()\n",
        "    xs.push(move value)\n",
        "    return xs\n",
        "fn main():\n",
        "    let xs: List[int] = empty_list()\n",
        "    print(xs.len())\n",
        "    let m: Map[string, int] = empty_map()\n",
        "    print(m.len())\n",
        "    let s: Set[string] = empty_set()\n",
        "    print(s.is_empty())\n",
        "    var item = 5\n",
        "    let one: List[int] = singleton(move item)\n",
        "    print(one.len())\n",
        "    match one.get_copy(0):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
    );
    assert_eq!(
        run_parity("generic_collection_constructors", source),
        "0\n0\ntrue\n1\n5\n"
    );
}

#[test]
fn generic_collection_bounds_and_modes_are_diagnosed() {
    let missing_map_bound = checked(concat!(
        "fn bad[K](m: Map[K, int]) -> int:\n",
        "    return m.len()\n",
    ));
    assert!(
        codes(&missing_map_bound).contains(&"E2030".to_owned()),
        "{:?}",
        missing_map_bound.diagnostics
    );

    let missing_set_bound = checked(concat!(
        "fn bad[T](s: Set[T]) -> int:\n",
        "    return s.len()\n",
    ));
    assert!(
        codes(&missing_set_bound).contains(&"E2030".to_owned()),
        "{:?}",
        missing_set_bound.diagnostics
    );

    let borrowed_move = checked(concat!(
        "fn bad[T](mut xs: List[T], x: T):\n",
        "    xs.push(move x)\n",
    ));
    assert!(
        codes(&borrowed_move).contains(&"E2001".to_owned()),
        "{:?}",
        borrowed_move.diagnostics
    );

    let missing_move = checked(concat!(
        "fn bad[T](mut xs: List[T], take x: T):\n",
        "    xs.push(x)\n",
    ));
    assert!(
        codes(&missing_move).contains(&"E2010".to_owned()),
        "{:?}",
        missing_move.diagnostics
    );

    let missing_copy = checked(concat!(
        "fn bad[T](xs: List[T]) -> Option[T]:\n",
        "    return xs.get_copy(0)\n",
    ));
    assert!(
        codes(&missing_copy).contains(&"E2030".to_owned()),
        "{:?}",
        missing_copy.diagnostics
    );

    let copy_bound_call = checked(concat!(
        "fn add_copy[T: Copy](mut xs: List[T], value: T):\n",
        "    xs.push(value)\n",
        "fn main():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let value = \"x\"\n",
        "    add_copy(mut xs, value)\n",
    ));
    assert!(
        codes(&copy_bound_call).contains(&"E2030".to_owned()),
        "{:?}",
        copy_bound_call.diagnostics
    );
}

#[test]
fn map_and_set_grow_rehash_and_reuse_tombstones() {
    let source = concat!(
        "fn map_put(mut m: Map[int, int], key: int, value: int):\n",
        "    match m.insert(key, value):\n",
        "        case Option.Some(previous):\n",
        "            return\n",
        "        case Option.None:\n",
        "            return\n",
        "fn set_add(mut s: Set[int], value: int):\n",
        "    if s.insert(value):\n",
        "        return\n",
        "fn main():\n",
        "    var m: Map[int, int] = Map[int, int]()\n",
        "    var i = 0\n",
        "    while i < 20:\n",
        "        map_put(mut m, i, i * 10)\n",
        "        i += 1\n",
        "    print(m.len())\n",
        "    print(m.contains_key(0))\n",
        "    print(m.contains_key(19))\n",
        "    print(m.contains_key(20))\n",
        "    var sum = 0\n",
        "    i = 0\n",
        "    while i < 20:\n",
        "        match m.get_copy(i):\n",
        "            case Option.Some(value):\n",
        "                sum += value\n",
        "            case Option.None:\n",
        "                sum += 10000\n",
        "        i += 1\n",
        "    print(sum)\n",
        "    var removed = 0\n",
        "    i = 0\n",
        "    while i < 20:\n",
        "        match m.remove(i):\n",
        "            case Option.Some(value):\n",
        "                removed += value\n",
        "            case Option.None:\n",
        "                removed += 10000\n",
        "        i += 2\n",
        "    print(removed)\n",
        "    print(m.len())\n",
        "    i = 0\n",
        "    while i < 20:\n",
        "        map_put(mut m, i, i * 100)\n",
        "        i += 2\n",
        "    print(m.len())\n",
        "    match m.get_copy(4):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match m.get_copy(5):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    i = 0\n",
        "    while i < 25:\n",
        "        set_add(mut s, i)\n",
        "        i += 1\n",
        "    print(s.len())\n",
        "    print(s.contains(24))\n",
        "    print(s.contains(25))\n",
        "    var set_removed = 0\n",
        "    i = 0\n",
        "    while i < 25:\n",
        "        match s.remove(i):\n",
        "            case Option.Some(value):\n",
        "                set_removed += value\n",
        "            case Option.None:\n",
        "                set_removed += 10000\n",
        "        i += 2\n",
        "    print(set_removed)\n",
        "    print(s.len())\n",
        "    i = 0\n",
        "    while i < 25:\n",
        "        set_add(mut s, i)\n",
        "        i += 2\n",
        "    print(s.len())\n",
        "    print(s.contains(22))\n",
    );
    assert_eq!(
        run_parity("collections_growth", source),
        "20\ntrue\ntrue\nfalse\n1900\n900\n10\n20\n400\n50\n25\ntrue\nfalse\n156\n12\n25\ntrue\n"
    );
}

#[test]
fn owned_string_maps_and_sets_survive_growth_and_clone() {
    let source = concat!(
        "fn map_put(mut m: Map[string, string], take key: string, take value: string):\n",
        "    match m.insert(move key, move value):\n",
        "        case Option.Some(previous):\n",
        "            return\n",
        "        case Option.None:\n",
        "            return\n",
        "fn set_add(mut s: Set[string], take value: string):\n",
        "    if s.insert(move value):\n",
        "        return\n",
        "fn work():\n",
        "    var m: Map[string, string] = Map[string, string]()\n",
        "    var i = 0\n",
        "    while i < 12:\n",
        "        let key = \"k\" + to_string(i)\n",
        "        let value = \"v\" + to_string(i)\n",
        "        map_put(mut m, move key, move value)\n",
        "        i += 1\n",
        "    print(m.len())\n",
        "    print(m.contains_key(\"k0\"))\n",
        "    print(m.contains_key(\"k11\"))\n",
        "    var copy = clone(m)\n",
        "    var removed_key = \"k3\"\n",
        "    match m.remove(move removed_key):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
        "    print(m.len())\n",
        "    print(m.contains_key(\"k3\"))\n",
        "    print(copy.len())\n",
        "    print(copy.contains_key(\"k3\"))\n",
        "    m.clear()\n",
        "    print(m.len())\n",
        "    print(copy.len())\n",
        "    var s: Set[string] = Set[string]()\n",
        "    i = 0\n",
        "    while i < 12:\n",
        "        let item = \"s\" + to_string(i)\n",
        "        set_add(mut s, move item)\n",
        "        i += 1\n",
        "    print(s.len())\n",
        "    print(s.contains(\"s11\"))\n",
        "    var set_copy = clone(s)\n",
        "    var gone = \"s4\"\n",
        "    match s.remove(move gone):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
        "    print(s.len())\n",
        "    print(set_copy.len())\n",
        "    var list: List[string] = List[string]()\n",
        "    var a = \"one\"\n",
        "    var b = \"two\"\n",
        "    list.push(move a)\n",
        "    list.push(move b)\n",
        "    var list_copy = clone(list)\n",
        "    print(list_copy.len())\n",
        "    match list.pop():\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(\"missing\")\n",
        "    print(list.len())\n",
        "    print(list_copy.len())\n",
        "fn main():\n",
        "    let baseline = live_allocations()\n",
        "    work()\n",
        "    print(live_allocations() - baseline)\n",
    );
    assert_eq!(
        run_parity("collections_clone_growth", source),
        "12\ntrue\ntrue\nv3\n11\nfalse\n12\ntrue\n0\n12\n12\ntrue\ns4\n11\n12\n2\ntwo\n1\n2\n0\n"
    );
}

#[test]
fn collection_elements_support_small_primitives() {
    let source = concat!(
        "fn main():\n",
        "    var bs: List[bool] = List[bool]()\n",
        "    bs.push(true)\n",
        "    bs.push(false)\n",
        "    print(bs.len())\n",
        "    print(bs.contains(true))\n",
        "    print(bs.contains(false))\n",
        "    match bs.get_copy(1):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(true)\n",
        "    print(bs.set_copy(0, false))\n",
        "    print(bs.contains(true))\n",
        "    bs.clear()\n",
        "    print(bs.len())\n",
        "    var m: Map[u16, u8] = Map[u16, u8]()\n",
        "    match m.insert(300, 7):\n",
        "        case Option.Some(value):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(1)\n",
        "    print(m.contains_key(300))\n",
        "    match m.get_copy(300):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    var s: Set[i8] = Set[i8]()\n",
        "    print(s.insert(-5))\n",
        "    print(s.contains(-5))\n",
        "    match s.remove(-5):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(0)\n",
    );
    assert_eq!(
        run_parity("collections_small_primitives", source),
        "2\ntrue\ntrue\nfalse\ntrue\nfalse\n0\n1\ntrue\n7\ntrue\ntrue\n-5\n"
    );
}

#[test]
fn invalid_list_insert_consumes_moved_values_without_leaking() {
    let source = concat!(
        "fn work():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let a = \"a\"\n",
        "    print(xs.insert(5, move a))\n",
        "    let b = \"b\"\n",
        "    xs.push(move b)\n",
        "    let c = \"c\"\n",
        "    print(xs.insert(9, move c))\n",
        "    print(xs.len())\n",
        "    let d = \"d\"\n",
        "    print(xs.insert(0, move d))\n",
        "    print(xs.len())\n",
        "fn main():\n",
        "    let baseline = live_allocations()\n",
        "    work()\n",
        "    print(live_allocations() - baseline)\n",
    );
    assert_eq!(
        run_parity("list_invalid_insert_cleanup", source),
        "false\nfalse\n1\ntrue\n2\n0\n"
    );
}

#[test]
fn nested_collections_clone_and_drop_cleanly() {
    let source = concat!(
        "fn work():\n",
        "    var outer: List[List[int]] = List[List[int]]()\n",
        "    var inner: List[int] = List[int]()\n",
        "    inner.push(7)\n",
        "    outer.push(move inner)\n",
        "    match outer.pop():\n",
        "        case Option.Some(value):\n",
        "            print(value.len())\n",
        "            match value.get_copy(0):\n",
        "                case Option.Some(item):\n",
        "                    print(item)\n",
        "                case Option.None:\n",
        "                    print(-1)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var maps: Map[string, List[int]] = Map[string, List[int]]()\n",
        "    var numbers: List[int] = List[int]()\n",
        "    numbers.push(3)\n",
        "    numbers.push(4)\n",
        "    let key = \"k\"\n",
        "    match maps.insert(move key, move numbers):\n",
        "        case Option.Some(previous):\n",
        "            print(0)\n",
        "        case Option.None:\n",
        "            print(1)\n",
        "    var copy = clone(maps)\n",
        "    print(maps.len())\n",
        "    print(copy.len())\n",
        "    let remove_key = \"k\"\n",
        "    match copy.remove(move remove_key):\n",
        "        case Option.Some(value):\n",
        "            print(value.len())\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    print(maps.len())\n",
        "    print(copy.len())\n",
        "fn main():\n",
        "    let baseline = live_allocations()\n",
        "    work()\n",
        "    print(live_allocations() - baseline)\n",
    );
    assert_eq!(
        run_parity("nested_collections", source),
        "1\n7\n1\n1\n1\n2\n1\n0\n0\n"
    );
}

#[test]
fn collections_cross_project_modules_and_run_natively() {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "yom-collections-project-{}-{counter}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("lists/src")).unwrap();
    fs::create_dir_all(root.join("app/src")).unwrap();
    fs::write(
        root.join("lists/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"lists\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
    )
    .unwrap();
    fs::write(
        root.join("lists/src/lib.yom"),
        concat!(
            "pub fn add_one(mut xs: List[int], value: int):\n",
            "    xs.push(value)\n",
            "pub fn first_int(xs: List[int]) -> int:\n",
            "    match xs.get_copy(0):\n",
            "        case Option.Some(value):\n",
            "            return value\n",
            "        case Option.None:\n",
            "            return -1\n",
            "pub fn make_list() -> List[int]:\n",
            "    var xs: List[int] = List[int]()\n",
            "    xs.push(9)\n",
            "    return xs\n",
        ),
    )
    .unwrap();
    fs::write(
        root.join("app/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\nlists = { path = \"../lists\" }\n",
    )
    .unwrap();
    let main = root.join("app/src/main.yom");
    fs::write(
        &main,
        concat!(
            "import lists\n",
            "fn main():\n",
            "    var xs: List[int] = List[int]()\n",
            "    lists.add_one(mut xs, 7)\n",
            "    print(lists.first_int(xs))\n",
            "    let other: List[int] = lists.make_list()\n",
            "    print(lists.first_int(other))\n",
        ),
    )
    .unwrap();
    let exe = root.join("app").join(if cfg!(windows) {
        "program.exe"
    } else {
        "program"
    });
    let build = build_file(&main, &exe);
    assert!(
        !build.has_errors() && !build.internal,
        "build failed: {:?}",
        build.diagnostics
    );
    let output = Command::new(&exe).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "7\n9\n");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn generic_templates_reject_resource_collection_storage() {
    let resource = concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
    );
    for body in [
        "fn bad[T]():\n    let xs = List[Ticket]()\n",
        "fn bad[T]():\n    let m = Map[Ticket, int]()\n",
        "fn bad[T]():\n    let xs: List[Option[Ticket]] = List[Option[Ticket]]()\n",
        "fn bad[T](xs: List[Option[Ticket]]) -> int:\n    return xs.len()\n",
    ] {
        let result = checked(format!("{resource}{body}").as_str());
        assert!(
            codes(&result).contains(&"E2026".to_owned()),
            "missing E2026 for {body:?}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn generic_enum_elements_use_static_copy_addressing() {
    let source = concat!(
        "enum Holder[T]:\n",
        "    Empty\n",
        "    Value(T)\n",
        "fn push_copy[T: Copy](mut xs: List[Holder[T]], value: Holder[T]):\n",
        "    xs.push(value)\n",
        "fn push_owned[T](mut xs: List[Holder[T]], take value: Holder[T]):\n",
        "    xs.push(move value)\n",
        "fn main():\n",
        "    var ints: List[Holder[int]] = List[Holder[int]]()\n",
        "    let number = Holder.Value(5)\n",
        "    push_copy(mut ints, number)\n",
        "    print(ints.len())\n",
        "    var words: List[Holder[string]] = List[Holder[string]]()\n",
        "    let word = Holder.Value(\"hi\")\n",
        "    push_owned(mut words, move word)\n",
        "    print(words.len())\n",
    );
    assert_eq!(run_parity("generic_enum_collection_copy", source), "1\n1\n");
    let missing_move = checked(concat!(
        "enum Holder[T]:\n",
        "    Empty\n",
        "    Value(T)\n",
        "fn bad[T](mut xs: List[Holder[T]], value: Holder[T]):\n",
        "    xs.push(value)\n",
    ));
    assert!(
        codes(&missing_move).contains(&"E2010".to_owned()),
        "{:?}",
        missing_move.diagnostics
    );
}

#[test]
fn list_type_errors_are_diagnosed() {
    let reserved = checked("struct List:\n    n: int\nfn main():\n    print(0)\n");
    assert!(
        codes(&reserved).contains(&"E2023".to_owned()),
        "{:?}",
        reserved.diagnostics
    );

    let missing_args = checked("fn main():\n    var xs: List = List()\n    print(0)\n");
    assert!(
        codes(&missing_args).iter().any(|code| code == "E2032"),
        "{:?}",
        missing_args.diagnostics
    );

    let wrong_count =
        checked("fn main():\n    var xs: List[int, int] = List[int, int]()\n    print(0)\n");
    assert!(
        codes(&wrong_count)
            .iter()
            .filter(|code| *code == "E2032")
            .count()
            >= 1,
        "{:?}",
        wrong_count.diagnostics
    );

    let non_copy_get = checked(concat!(
        "fn main():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let v = xs.get_copy(0)\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&non_copy_get).contains(&"E2030".to_owned()),
        "{:?}",
        non_copy_get.diagnostics
    );

    let moved_element = checked(concat!(
        "fn main():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let one = \"one\"\n",
        "    xs.push(one)\n",
        "    print(0)\n",
    ));
    assert!(
        codes(&moved_element).contains(&"E2010".to_owned()),
        "{:?}",
        moved_element.diagnostics
    );
}

#[test]
fn counted_collection_hash_parity() {
    let source = concat!(
        "fn hash_of[T: Hashable](x: T) -> int:\n",
        "    return x.hash()\n",
        "fn main():\n",
        "    print(hash_of(\"\"))\n",
        "    print(hash_of(\"a\"))\n",
        "    print(hash_of(\"a\\0\"))\n",
        "    print(hash_of(\"a\\0b\"))\n",
        "    print(hash_of(\"a\\0c\"))\n",
        "    print(hash_of(\"é\\0b\"))\n",
    );
    let cases: [&[u8]; 6] = [
        &[],
        b"a",
        &[b'a', 0],
        &[b'a', 0, b'b'],
        &[b'a', 0, b'c'],
        &[0xC3, 0xA9, 0, b'b'],
    ];
    let mut expected = String::new();
    for bytes in cases {
        let mut hash: u64 = 14695981039346656037_u64;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(1099511628211);
        }
        expected.push_str(&format!("{}\n", hash as i64));
    }
    assert_eq!(run_parity("counted_collection_hash", source), expected);
}

#[test]
fn counted_collection_key_parity() {
    let source = concat!(
        "fn work():\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    let a = \"a\"\n",
        "    match m.insert(move a, 1):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "            assert false\n",
        "        case Option.None:\n",
        "            assert true\n",
        "    let b = \"a\\0b\"\n",
        "    match m.insert(move b, 2):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "            assert false\n",
        "        case Option.None:\n",
        "            assert true\n",
        "    let c = \"a\\0c\"\n",
        "    match m.insert(move c, 3):\n",
        "        case Option.Some(previous):\n",
        "            print(previous)\n",
        "            assert false\n",
        "        case Option.None:\n",
        "            assert true\n",
        "    print(m.len())\n",
        "    match m.get_copy(\"a\"):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match m.get_copy(\"a\\0b\"):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    match m.get_copy(\"a\\0c\"):\n",
        "        case Option.Some(value):\n",
        "            print(value)\n",
        "        case Option.None:\n",
        "            print(-1)\n",
        "    var s: Set[string] = Set[string]()\n",
        "    let s1 = \"a\"\n",
        "    print(s.insert(move s1))\n",
        "    let s2 = \"a\\0b\"\n",
        "    print(s.insert(move s2))\n",
        "    let s3 = \"a\\0c\"\n",
        "    print(s.insert(move s3))\n",
        "    let dup = \"a\\0b\"\n",
        "    print(s.insert(move dup))\n",
        "    print(s.len())\n",
        "fn main():\n",
        "    let baseline = live_allocations()\n",
        "    work()\n",
        "    print(live_allocations() - baseline)\n",
    );
    assert_eq!(
        run_parity("counted_collection_keys", source),
        "3\n1\n2\n3\ntrue\ntrue\ntrue\nfalse\n3\n0\n"
    );
}
