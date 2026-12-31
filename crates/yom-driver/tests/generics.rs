//! Stage 1: concrete instances must pass the same ownership, MIR and
//! native execution paths as a hand-written concrete function.

use std::fs;
use std::process::Command;
use std::time::Instant;
use yom_driver::{build_file, check_file};
use yom_hir::{HirModule, monomorphize};
use yom_mir::{ExecutionOutcome, Interpreter};
use yom_source::{SourceFile, SourceId};

fn hir(source: &str) -> HirModule {
    let file = SourceFile::new(SourceId::from_index(0), "generic.yom", source);
    let lexed = yom_lexer::lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = yom_parser::parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = yom_resolve::resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = yom_types::check_module(&parsed.module, &resolved.resolution);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    for info in checked.info.enums().iter().filter(|e| e.template.is_some()) {
        let ty = yom_types::Type::Enum(info.symbol);
        assert_eq!(checked.info.canonical_type_of(ty), None);
    }
    yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info).unwrap()
}

fn parity(label: &str, source: &str, count: usize, stdout: &str) -> u64 {
    let mut module = hir(source);
    if count != 0 {
        assert!(yom_mir::lower_module(&module).is_err());
    }
    assert_eq!(monomorphize(&mut module).unwrap(), count);
    let mir = yom_mir::lower_module(&module).unwrap();
    let errors = yom_ownership::validate_module(&mir);
    assert!(errors.is_empty(), "{errors:?}");
    let verified = yom_mir::verify_module(&mir).unwrap();
    let result = Interpreter::new().run_main(&verified);
    assert!(matches!(
        result.outcome,
        ExecutionOutcome::Exited { code: 0 }
    ));
    assert_eq!(result.stdout, stdout);

    let dir = std::env::temp_dir().join(format!("yom-generic-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("program.yom");
    let exe = dir.join(if cfg!(windows) { "out.exe" } else { "out" });
    fs::write(&path, source).unwrap();
    let build = build_file(&path, &exe);
    assert!(!build.has_errors(), "{:?}", build.diagnostics);
    let native = Command::new(&exe).output().unwrap();
    assert!(native.status.success(), "{native:?}");
    assert_eq!(native.stdout, stdout.as_bytes());
    assert!(native.stderr.is_empty());
    let bytes = fs::metadata(exe).unwrap().len();
    fs::remove_dir_all(dir).unwrap();
    bytes
}

#[test]
fn distinct_instances_reuse_direct_targets_and_transfer_owned_values() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn second[A, B](a: A, b: B) -> B:\n    return b\n",
        "fn transfer[T](take x: T) -> T:\n    return x\n",
        "fn main():\n",
        "    print(id(id(7)))\n",
        "    let n: u8 = id(9)\n    print(id[u8](n))\n",
        "    print(second(true, 11))\n",
        "    let s = \"owned\"\n    let t = transfer(move s)\n    print(t)\n",
    );
    parity("projection", source, 4, "7\n9\n11\nowned\n");
}

#[test]
fn forwarding_uses_symbolic_slots_and_reuses_direct_targets() {
    let source = concat!(
        "fn wrap[A, B](a: A, b: B) -> A:\n    return second[B, A](b, a)\n",
        "fn second[X, Y](x: X, y: Y) -> Y:\n    return y\n",
        "fn main():\n    print(wrap(7, true))\n    print(second(false, 8))\n",
    );
    parity("forward", source, 2, "7\n8\n");
}

fn chain(depth: usize, last: &str) -> String {
    let mut source = String::new();
    for i in 1..depth {
        source.push_str(&format!(
            "fn f{i}[T](x: T) -> T:\n    return f{}(x)\n",
            i + 1
        ));
    }
    source.push_str(&format!(
        "fn f{depth}[T](x: T) -> T:\n    return {last}\nfn main():\n    print(f1(7))\n"
    ));
    source
}

#[test]
fn recursive_edges_reuse_reserved_keys_before_depth_checks() {
    for depth in [1, 2, 64] {
        let mut module = hir(&chain(depth, "f1(x)"));
        assert_eq!(monomorphize(&mut module).unwrap(), depth);
        let mir = yom_mir::lower_module(&module).unwrap();
        assert!(yom_ownership::validate_module(&mir).is_empty());
        yom_mir::verify_module(&mir).unwrap();
    }
    parity("depth", &chain(64, "x"), 64, "7\n");
    let path = std::env::temp_dir().join(format!("generic-depth-{}.yom", std::process::id()));
    fs::write(&path, chain(65, "x")).unwrap();
    let result = check_file(&path);
    fs::remove_file(path).unwrap();
    assert!(!result.internal);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| { d.code.as_str() == "E2032" && d.message.contains("depth exceeds 64") })
    );
}

#[test]
fn generic_contract_fields_use_the_layout_of_each_binding() {
    let source = concat!(
        "struct Tagged[T]:\n    item: T\n    tag: int\n",
        "fn carry[A, B](take x: Tagged[A], y: Tagged[B]) -> Tagged[A]:\n",
        "    requires x.tag < y.tag\n    ensures result.tag == old(x.tag)\n",
        "    ensures result.tag < y.tag\n    return x\n",
        "fn main():\n    let a = Tagged { item: \"keep\", tag: 1 }\n",
        "    let b = Tagged { item: true, tag: 2 }\n",
        "    let first = carry(move a, b)\n    print(first.item)\n",
        "    let c = Tagged { item: \"last\", tag: 3 }\n",
        "    let second = carry(move b, c)\n    print(second.tag)\n",
    );
    parity("contract_receivers", source, 2, "keep\n2\n");
}

#[test]
fn generic_option_and_result_signatures_match_compiler_types() {
    let source = concat!(
        "fn forward[T](take x: Option[T]) -> Option[T]:\n    return x\n",
        "fn pick[T](take x: Option[T], take fallback: T) -> T:\n",
        "    match x:\n        case Option.None:\n            return fallback\n",
        "        case Option.Some(v):\n            return v\n",
        "fn value[T, E](take x: Result[T, E], take fallback: T) -> T:\n",
        "    match x:\n        case Result.Ok(v):\n            return v\n",
        "        case Result.Err(e):\n            return fallback\n",
        "fn main():\n",
        "    let first = Option.Some(\"owned\")\n",
        "    let kept = forward(move first)\n",
        "    match kept:\n        case Option.Some(v):\n            print(v)\n",
        "        case Option.None:\n            print(\"none\")\n",
        "    let second = Option.Some(7)\n    let fallback = 0\n",
        "    print(pick(move second, move fallback))\n",
        "    let ok: Result[int, string] = Result.Ok(9)\n    let spare = 0\n",
        "    print(value(move ok, move spare))\n",
        "    let err: Result[int, string] = Result.Err(\"bad\")\n",
        "    let spare2 = 3\n    print(value(move err, move spare2))\n",
    );
    parity("generic_option_result", source, 3, "owned\n7\n9\n3\n");
}

#[test]
fn generic_option_and_result_constructions_use_expected_types() {
    let source = concat!(
        "fn wrap[T](take x: T) -> Option[T]:\n    return Option.Some(x)\n",
        "fn empty[T](x: T) -> Option[T]:\n    return Option.None\n",
        "fn make[T](take x: T, flag: bool) -> Result[T, string]:\n",
        "    if flag:\n        return Result.Ok(x)\n",
        "    return Result.Err(\"bad\")\n",
        "fn unit[T](x: T, flag: bool) -> Result[void, string]:\n",
        "    if flag:\n        return Result.Ok\n",
        "    return Result.Err(\"failed\")\n",
        "fn main():\n    let a = \"owned\"\n",
        "    match wrap(move a):\n        case Option.Some(v):\n            print(v)\n",
        "        case Option.None:\n            print(\"none\")\n",
        "    let b = empty(true)\n    match b:\n",
        "        case Option.Some(v):\n            print(v)\n",
        "        case Option.None:\n            print(\"none\")\n",
        "    let c = \"good\"\n    match make(move c, true):\n",
        "        case Result.Ok(v):\n            print(v)\n",
        "        case Result.Err(e):\n            print(e)\n",
        "    let d = \"ignored\"\n    match make(move d, false):\n",
        "        case Result.Ok(v):\n            print(v)\n",
        "        case Result.Err(e):\n            print(e)\n",
        "    match unit(true, true):\n        case Result.Ok:\n            print(\"ok\")\n",
        "        case Result.Err(e):\n            print(e)\n",
        "    match unit(false, false):\n        case Result.Ok:\n            print(\"ok\")\n",
        "        case Result.Err(e):\n            print(e)\n",
    );
    parity(
        "generic_option_result_build",
        source,
        4,
        "owned\nnone\ngood\nbad\nok\nfailed\n",
    );
}

#[test]
fn generic_option_values_forward_through_bare_type_parameters() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn take_id[T](take x: T) -> T:\n    return x\n",
        "fn wrap[T](take x: T) -> Option[T]:\n    return id(Option.Some(x))\n",
        "fn pass[T](take x: Option[T]) -> Option[T]:\n    return take_id(move x)\n",
        "fn count[T](x: T, y: T) -> int:\n    return 2\n",
        "fn nested[T](take x: Option[Option[T]]) -> int:\n",
        "    return count[Option[Option[T]]](x, x)\n",
        "fn nested_result[T](take x: Option[Result[T, string]]) -> int:\n",
        "    return count[Option[Result[T, string]]](x, x)\n",
        "fn main():\n    let inner = Option.Some(\"owned\")\n",
        "    let kept = pass(move inner)\n    match kept:\n",
        "        case Option.Some(v):\n            print(v)\n        case Option.None:\n            print(\"none\")\n",
        "    let number = Option.Some(3)\n    let kept_number = pass(move number)\n    match kept_number:\n",
        "        case Option.Some(n):\n            print(n)\n        case Option.None:\n            print(0)\n",
        "    let seed = 4\n    let wrapped = wrap(move seed)\n    match wrapped:\n",
        "        case Option.Some(n):\n            print(n)\n        case Option.None:\n            print(0)\n",
        "    let one = Option.Some(\"nested\")\n    let outer = Option.Some(one)\n",
        "    print(nested(move outer))\n",
        "    let ok: Result[string, string] = Result.Ok(\"ok\")\n",
        "    let nested_ok = Option.Some(ok)\n    print(nested_result(move nested_ok))\n",
    );
    parity("generic_option_forward", source, 10, "owned\n3\n4\n2\n2\n");
}

#[test]
fn template_projections_reach_nested_compiler_types() {
    let source = concat!(
        "struct Box[T]:\n    value: T\n",
        "fn count[T](x: T) -> int:\n    return 1\n",
        "fn wrap[T](take x: T) -> Box[Option[T]]:\n",
        "    let b = Box { value: Option.Some(x) }\n    return b\n",
        "fn peek[T](take b: Box[Option[T]]) -> int:\n    return count(b.value)\n",
        "fn main():\n    let s = \"nested\"\n    let outer = wrap(move s)\n",
        "    print(peek(move outer))\n",
        "    let empty: Box[Option[string]] = Box { value: Option.None }\n",
        "    print(peek(move empty))\n",
    );
    parity("nested_projection", source, 3, "1\n1\n");
}

#[test]
fn mismatched_option_argument_reports_type_error_without_gate() {
    let source = concat!(
        "fn count[T](x: T, y: T) -> int:\n    return 2\n",
        "fn bad[T](take x: T) -> int:\n    return count[int](Option.Some(x), 1)\n",
        "fn main():\n    print(0)\n",
    );
    let path = std::env::temp_dir().join(format!("yom-option-mismatch-{}.yom", std::process::id()));
    fs::write(&path, source).unwrap();
    let result = check_file(&path);
    fs::remove_file(path).unwrap();
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    assert_eq!(result.diagnostics[0].code.as_str(), "E2005");
    assert!(
        !result.diagnostics[0].message.contains("generic execution"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn symbolic_scalar_projections_are_completed_snapshots() {
    let source = concat!(
        "struct Batch[T]:\n    item: T\n    tag: int\n",
        "fn first_arg[A, B](x: A, mut y: B) -> int:\n    return 0\n",
        "fn mutate_first[A, B](mut x: A, y: B) -> int:\n    return 0\n",
        "fn take_second[A, B](x: A, take y: B) -> int:\n    return 0\n",
        "fn read_mut[T](mut x: Batch[T]) -> int:\n    return first_arg(x.tag, mut x)\n",
        "fn mut_read[T](mut x: Batch[T]) -> int:\n    return mutate_first(mut x, x.tag)\n",
        "fn move_after_scalar[T](take x: Batch[T]) -> int:\n",
        "    return take_second(x.tag, move x)\n",
        "fn main():\n    var a = Batch { item: \"owned\", tag: 1 }\n",
        "    print(read_mut(mut a))\n    print(mut_read(mut a))\n",
        "    print(move_after_scalar(move a))\n",
    );
    parity("symbolic_scalar_fields", source, 6, "0\n0\n0\n");
}

#[test]
fn unit_result_match_binds_no_ok_payload() {
    let source = concat!(
        "fn choose[T](take x: Result[void, T], take fallback: T) -> T:\n",
        "    match x:\n        case Result.Ok:\n            return fallback\n",
        "        case Result.Err(e):\n            return e\n",
        "fn unused[T](x: Result[void, T], fallback: T) -> T:\n",
        "    match x:\n        case Result.Ok:\n            return fallback\n",
        "        case Result.Err(e):\n            return e\n",
        "fn main():\n    let ok: Result[void, string] = Result.Ok\n",
        "    let spare = \"yes\"\n    print(choose(move ok, move spare))\n",
        "    let err: Result[void, string] = Result.Err(\"no\")\n",
        "    let spare2 = \"unused\"\n    print(choose(move err, move spare2))\n",
    );
    parity("unit_result_match", source, 1, "yes\nno\n");
}

#[test]
fn template_match_keeps_user_result_nominal() {
    let source = concat!(
        "enum Result[T, E]:\n    Err(E) = 3\n    Ok(T) = 5\n",
        "fn choose[T, E](take r: Result[T, E], take fallback: E) -> E:\n",
        "    match r:\n        case Result.Ok(v):\n            return fallback\n",
        "        case Result.Err(e):\n            return e\n",
        "fn main():\n    let first: Result[int, string] = Result.Ok(7)\n",
        "    let spare = \"ok\"\n    print(choose(move first, move spare))\n",
        "    let second: Result[int, string] = Result.Err(\"bad\")\n",
        "    let spare2 = \"unused\"\n    print(choose(move second, move spare2))\n",
    );
    parity("template_user_result", source, 1, "ok\nbad\n");
}

#[test]
fn template_match_returns_owned_payloads_for_both_arms() {
    let source = concat!(
        "enum Choice[T]:\n    Empty = 4\n    Value(T) = 9\n",
        "fn get[T](take x: Choice[T], take fallback: T) -> T:\n",
        "    match x:\n        case Choice.Empty:\n            return fallback\n",
        "        case Choice.Value(v):\n            return v\n",
        "fn main():\n    let first = Choice.Value(\"owned\")\n",
        "    let unused = \"unused\"\n    print(get(move first, move unused))\n",
        "    let blank: Choice[string] = Choice.Empty\n    let fallback = \"fallback\"\n",
        "    print(get(move blank, move fallback))\n",
        "    let seven = Choice.Value(7)\n    let zero = 0\n    print(get(move seven, move zero))\n",
        "    let e = Choice.Value(\"local\")\n    let other = \"other\"\n",
        "    print(get(move e, move other))\n",
    );
    parity("template_match", source, 2, "owned\nfallback\n7\nlocal\n");
}

#[test]
fn template_match_binds_fixed_fields_and_reads_call_results() {
    let source = concat!(
        "enum Event[T]:\n    Ping = 1\n    Update(T, int) = 2\n",
        "fn pick[T](take x: T, flag: bool) -> Event[T]:\n",
        "    if flag:\n        return Event.Update(x, 5)\n",
        "    let idle: Event[T] = Event.Ping\n    return idle\n",
        "fn direct[T](take x: T, flag: bool) -> int:\n",
        "    match pick(move x, flag):\n",
        "        case Event.Ping:\n            return 0\n",
        "        case Event.Update(item, n):\n            return n + 1\n",
        "fn code[T](take x: T, flag: bool) -> int:\n",
        "    let picked = pick(move x, flag)\n    match picked:\n",
        "        case Event.Ping:\n            return 0\n",
        "        case Event.Update(item, n):\n            print(n)\n            return n + 1\n",
        "fn read_code[T](x: Event[T]) -> int:\n    match x:\n",
        "        case Event.Ping:\n            return 0\n",
        "        case Event.Update(item, n):\n            return n\n",
        "fn main():\n    let text = \"owned\"\n    print(code(move text, true))\n",
        "    let n = 1\n    print(direct(move n, false))\n",
        "    let event = Event.Update(2, 9)\n    print(read_code(event))\n",
    );
    parity("template_match_fields", source, 5, "5\n6\n0\n9\n");
}

#[test]
fn template_match_keeps_user_option_nominal() {
    let source = concat!(
        "enum Option[T]:\n    None = 8\n    Some(T) = 12\n",
        "fn total[T](take x: Option[T], take fallback: T) -> T:\n",
        "    match x:\n        case Option.None:\n            return fallback\n",
        "        case Option.Some(v):\n            return v\n",
        "fn main():\n    let first = Option.Some(\"value\")\n",
        "    let unused = \"unused\"\n    print(total(move first, move unused))\n",
        "    let none: Option[string] = Option.None\n    let fallback = \"fallback\"\n",
        "    print(total(move none, move fallback))\n",
    );
    parity("template_match_option", source, 1, "value\nfallback\n");
}

#[test]
fn template_enum_literals_preserve_owned_payloads_and_unit_context() {
    let source = concat!(
        "enum Event[A, B]:\n    Empty = 4\n    Pair(B, A) = 9\n",
        "fn pack[X, Y](take x: X, y: Y) -> Event[Y, X]:\n",
        "    let item = Event.Pair(x, y)\n    return item\n",
        "fn empty[T](x: T) -> Event[int, T]:\n    return Event.Empty\n",
        "fn show(take e: Event[int, string]):\n    match e:\n",
        "        case Event.Empty:\n            print(0)\n",
        "        case Event.Pair(s, n):\n            print(s)\n            print(n)\n",
        "fn main():\n    let s = \"owned\"\n    let full = pack(move s, 7)\n",
        "    let blank = empty(\"unused\")\n    show(move full)\n    show(move blank)\n",
    );
    parity("template_enum", source, 2, "owned\n7\n0\n");
}

#[test]
fn template_enum_literals_infer_unit_type_from_later_argument() {
    let source = concat!(
        "enum Choice[T]:\n    Empty\n    Value(T)\n",
        "fn first[A](x: A, y: A) -> A:\n    return x\n",
        "fn infer[T](x: T) -> Choice[T]:\n",
        "    let choice = first(Choice.Empty, Choice.Value(x))\n    return choice\n",
        "fn main():\n    match infer(3):\n        case Choice.Empty:\n            print(0)\n",
        "        case Choice.Value(n):\n            print(n)\n",
    );
    parity("template_enum_context", source, 2, "0\n");
}

#[test]
fn template_enum_literals_keep_user_option_nominal() {
    let source = concat!(
        "enum Option[T]:\n    None = 8\n    Some(T) = 12\n",
        "fn choose[T](x: T, flag: bool) -> Option[T]:\n",
        "    if flag:\n        return Option.Some(x)\n",
        "    let nothing: Option[T] = Option.None\n    return nothing\n",
        "fn main():\n    match choose(5, true):\n",
        "        case Option.None:\n            print(0)\n",
        "        case Option.Some(n):\n            print(n)\n",
        "    match choose(6, false):\n        case Option.None:\n            print(0)\n",
        "        case Option.Some(n):\n            print(n)\n",
    );
    parity("template_user_option", source, 1, "5\n0\n");
}

#[test]
fn template_struct_literals_infer_and_preserve_owned_fields() {
    let source = concat!(
        "struct Box[T]:\n    value: T\n",
        "struct Tag[T]:\n    n: int\n",
        "fn wrap[T](take x: T) -> Box[T]:\n    let saved = Box { value: x }\n    return saved\n",
        "fn mark[T](x: T) -> Tag[T]:\n    let t: Tag[T] = Tag { n: 8 }\n    return t\n",
        "fn main():\n    let s = \"owned\"\n    let b = wrap(move s)\n",
        "    print(b.value)\n    let t = mark(b)\n    print(t.n)\n",
    );
    parity("template_struct", source, 2, "owned\n8\n");
}

#[test]
fn nominal_forwarding_reports_both_type_arguments() {
    let source = concat!(
        "struct Box[T]:\n    value: T\n",
        "fn read[T](x: Box[T]) -> T:\n    return x.value\n",
        "fn bad[A, B](x: Box[A]) -> B:\n    return read(x)\n",
        "fn main():\n    print(0)\n",
    );
    let path = std::env::temp_dir().join(format!("yom-box-{}.yom", std::process::id()));
    fs::write(&path, source).unwrap();
    let result = check_file(&path);
    fs::remove_file(path).unwrap();
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    assert_eq!(result.diagnostics[0].code.as_str(), "E2005");
    assert_eq!(
        result.diagnostics[0].message,
        "expected `Box[B]`, found `Box[A]`"
    );
}

#[test]
fn nominal_forwarding_maps_callee_slots_into_the_caller() {
    let source = concat!(
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "fn second[X, Y](p: Pair[Y, X]) -> X:\n    return p.right\n",
        "fn pass[T](x: T) -> T:\n    return x\n",
        "fn relay[A, B](p: Pair[A, B]) -> B:\n    return second(pass(p))\n",
        "fn main():\n    let p = Pair { left: true, right: 7 }\n",
        "    print(relay(p))\n    print(second(p))\n",
    );
    parity("nominal_forward", source, 3, "7\n7\n");
}

#[test]
fn nominal_forwarding_preserves_owned_results() {
    let source = concat!(
        "struct Box[T]:\n    value: T\n",
        "enum Choice[T]:\n    Value(T)\n",
        "fn carry[T](take x: Box[T]) -> Box[T]:\n    return x\n",
        "fn send[T](take x: Choice[T]) -> Choice[T]:\n    return x\n",
        "fn relay[T](take x: Box[T]) -> Box[T]:\n    return carry(move x)\n",
        "fn route[T](take x: Choice[T]) -> Choice[T]:\n    let y = send(move x)\n    return y\n",
        "fn main():\n    let b = Box { value: \"owned\" }\n",
        "    let result_box = relay(move b)\n    print(result_box.value)\n",
        "    let c = Choice.Value(\"enum\")\n    match route(move c):\n",
        "        case Choice.Value(v):\n            print(v)\n",
    );
    parity("nominal_owned", source, 4, "owned\nenum\n");
}

#[test]
fn nominal_signatures_project_and_reuse_concrete_layouts() {
    let source = concat!(
        "struct Box[T]:\n    tag: int\n    value: T\n",
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "fn unwrap[T](box: Box[T]) -> T:\n    return box.value\n",
        "fn tag[T](box: Box[T]) -> int:\n    return box.tag\n",
        "fn right[A, B](p: Pair[B, A]) -> A:\n    return p.right\n",
        "fn carry[T](take x: Box[T]) -> Box[T]:\n    let saved: Box[T] = x\n    return saved\n",
        "fn main():\n    let b = Box { tag: 7, value: 42 }\n",
        "    print(unwrap(b))\n    print(unwrap(b))\n",
        "    let tiny: u8 = unwrap(Box { tag: 0, value: 9 })\n    print(tiny)\n",
        "    print(right(Pair { left: true, right: 3 }))\n",
        "    let s = Box { tag: 5, value: \"owned\" }\n    print(tag(s))\n",
        "    let moved: Box[string] = carry(move s)\n    print(moved.value)\n",
    );
    parity("nominal_signatures", source, 5, "42\n42\n9\n3\n5\nowned\n");
}

#[test]
fn nominal_signatures_preserve_phantom_and_enum_arguments() {
    let source = concat!(
        "struct Tag[T]:\n    n: int\n",
        "enum Choice[T]:\n    Value(T)\n",
        "fn read[T](x: Tag[T]) -> int:\n    return x.n\n",
        "fn keep[T](take x: Choice[T]) -> Choice[T]:\n    return x\n",
        "fn main():\n    let a: Tag[int] = Tag { n: 1 }\n",
        "    let b: Tag[bool] = Tag { n: 2 }\n    print(read(a))\n    print(read(b))\n",
        "    let c = Choice.Value(\"payload\")\n    match keep(move c):\n",
        "        case Choice.Value(v):\n            print(v)\n",
    );
    parity("nominal_enum", source, 3, "1\n2\npayload\n");
}

#[test]
fn generic_bodies_call_concrete_helpers_in_order() {
    let source = concat!(
        "fn compute[T](item: T, n: int) -> int:\n    let first = step(n)\n",
        "    report(first)\n    return step(first) + 1\n",
        "fn step(n: int) -> int:\n    requires n >= 0\n    print(n)\n    return n + 1\n",
        "fn report(n: int):\n    print(n + 10)\n",
        "fn main():\n    print(compute(true, 1))\n    print(compute(\"text\", 3))\n",
    );
    parity("concrete_helpers", source, 2, "1\n12\n2\n4\n3\n14\n4\n6\n");
}

#[test]
fn generic_forwarding_transfers_and_writes_back() {
    let source = concat!(
        "fn pass[T](take x: T) -> T:\n    return x\n",
        "fn replace[T](mut dst: T, take src: T):\n    dst = pass(move src)\n",
        "fn relay[T](mut dst: T, take src: T):\n    let next = pass(move src)\n",
        "    replace(mut dst, move next)\n",
        "fn main():\n    var text = \"old\"\n    let fresh = \"new\"\n",
        "    relay(mut text, move fresh)\n    print(text)\n",
        "    var n = 1\n    let m = 8\n    relay(mut n, move m)\n    print(n)\n",
    );
    parity("forward_modes", source, 6, "new\n8\n");
}

#[test]
fn generic_procedures_forward_and_drop_owned_arguments() {
    let source = concat!(
        "fn log[T](x: T, n: int):\n    ensures n >= 0\n",
        "    if n == 0:\n        return\n    print(n)\n",
        "fn consume[T](take x: T):\n    log(x, 0)\n    log(x, 7)\n",
        "fn main():\n    let text = \"owned\"\n    consume(move text)\n    log(true, 9)\n",
    );
    parity("procedures", source, 3, "7\n9\n");
}

#[test]
fn generic_control_flow_calls_boolean_helpers_at_each_use() {
    let source = concat!(
        "fn below[T](x: T, i: int) -> bool:\n    return i < 3\n",
        "fn steps[T](x: T) -> int:\n    var i = 0\n",
        "    assert below(x, i)\n    while below(x, i):\n",
        "        invariant i <= 3\n        i += 1\n",
        "    if below(x, i):\n        return 0\n    return i\n",
        "fn main():\n    print(steps(true))\n    print(steps(\"read\"))\n",
    );
    parity("boolean_helpers", source, 4, "3\n3\n");
}

#[test]
fn generic_loops_preserve_symbolic_bindings_and_owned_exits() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn repeat[T](x: T, n: int) -> T:\n",
        "    var value = x\n    var i = 0\n    while i < n:\n",
        "        invariant i >= 0\n        i += 1\n        if i == 1:\n            continue\n",
        "        value = id(value)\n        if i == 3:\n            break\n",
        "    return value\n",
        "fn choose[T](take x: T, take y: T, n: int) -> T:\n",
        "    var i = 0\n    while i < n:\n        i += 1\n",
        "        if i == 2:\n            return x\n    return y\n",
        "fn main():\n    print(repeat(9, 4))\n    print(repeat(true, 2))\n",
        "    let a = \"left\"\n    let b = \"right\"\n    print(choose(move a, move b, 3))\n",
    );
    parity("generic_loops", source, 5, "9\ntrue\nleft\n");
}

#[test]
fn forwarded_options_preserve_types_and_bound_growing_recursion() {
    let source = concat!(
        "fn count[T](x: T, y: T) -> int:\n    return 2\n",
        "fn pair[T](x: T) -> int:\n    return count(Option.Some(x), Option.Some(x))\n",
        "fn explicit[T](x: T) -> int:\n    return count[Option[T]](Option.Some(x), Option.Some(x))\n",
        "fn main():\n    print(pair(3))\n    print(pair(true))\n    print(explicit(true))\n",
    );
    parity("option_call", source, 5, "2\n2\n2\n");
    let path = std::env::temp_dir().join(format!("generic-growth-{}.yom", std::process::id()));
    fs::write(
        &path,
        "fn grow[T](x: T) -> int:\n    return grow(Option.Some(x))\nfn main():\n    print(grow(1))\n",
    )
    .unwrap();
    let result = check_file(&path);
    fs::remove_file(path).unwrap();
    assert!(!result.internal);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| { d.code.as_str() == "E2032" && d.message.contains("depth exceeds 64") }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn aggregate_arguments_follow_forward_layouts_and_owned_moves() {
    let source = concat!(
        "struct Row:\n    cell: Choice[Box[Point]]\n",
        "struct Box[T]:\n    tag: u8\n    value: T\n",
        "enum Choice[T]:\n    Value(T)\n",
        "struct Point:\n    x: int\n    y: int\n",
        "struct Label:\n    text: string\n",
        "fn main():\n    let p = Point { x: 3, y: 4 }\n",
        "    let b = Box { tag: 1, value: p }\n",
        "    let row = Row { cell: Choice.Value(b) }\n    let other = row\n",
        "    match row.cell:\n        case Choice.Value(v):\n            print(v.value.y)\n",
        "    let label = Box { tag: 2, value: Label { text: \"ok\" } }\n",
        "    let item = Choice.Value(label)\n    match item:\n",
        "        case Choice.Value(v):\n            print(v.value.text)\n",
        "    let a: Box[[int; 2]] = Box { tag: 3, value: [5, 6] }\n",
        "    print(a.value[1])\n",
        "    let n: Box[Option[int]] = Box { tag: 4, value: Option.Some(8) }\n",
        "    match n.value:\n        case Option.Some(k):\n            print(k)\n",
        "        case Option.None:\n            print(0)\n",
    );
    let module = hir(source);
    let find = |name: &str| module.structs.iter().find(|s| s.name == name).unwrap();
    assert!(find("Row").copyable);
    assert_eq!(find("Box[Point]").fields[1].offset, 8);
    assert_eq!(find("Box[Point]").layout.size, 24);
    assert!(!find("Box[Label]").copyable);
    parity("aggregate_arguments", source, 0, "4\nok\n6\n8\n");
}

#[test]
fn nominal_constructors_use_sibling_evidence_before_defaulting() {
    let source = concat!(
        "enum Choice[T]:\n    Empty\n    Value(T)\n",
        "struct Box[T]:\n    value: T\n",
        "fn first[T](a: T, b: T) -> T:\n    return a\n",
        "fn main():\n    let a = first(Choice.Empty, Choice.Value(7))\n",
        "    let b = first(Choice.Value(8), Choice.Empty())\n",
        "    let c: Choice[u8] = Choice.Empty\n",
        "    let d = first(Choice.Value(9), c)\n",
        "    let e: Box[u8] = Box { value: 1 }\n",
        "    let f = first(Box { value: 10 }, e)\n",
        "    let check_a: Choice[int] = a\n    let check_b: Choice[int] = b\n",
        "    let check_d: Choice[u8] = d\n    print(f.value)\n",
    );
    parity("nominal_context", source, 3, "10\n");
}

#[test]
fn user_option_in_ordinary_aggregates_reuses_one_private_layout() {
    let source = concat!(
        "struct Holder:\n    item: Option[u8]\n",
        "enum Event:\n    Received(Option[u8])\n",
        "enum Option[T]:\n    Some(T)\n    None\n",
        "fn main():\n    let h = Holder { item: Option.Some(42) }\n",
        "    match Event.Received(h.item):\n        case Event.Received(item):\n",
        "            match item:\n                case Option.Some(n):\n",
        "                    print(n)\n                case Option.None:\n                    print(0)\n",
    );
    assert_eq!(hir(source).enums.len(), 2);
    parity("user_option", source, 0, "42\n");
}

#[test]
fn user_result_is_not_a_compiler_result() {
    let source = concat!(
        "enum Result[T, E]:\n    Ok(T)\n    Err(E)\n",
        "fn make() -> Result[int, bool]:\n    return Result.Ok(1)\n",
        "fn main():\n    let unused = make()\n    print(1)\n",
    );
    parity("user_result", source, 0, "1\n");
}

#[test]
fn generic_enum_variants_keep_tags_layouts_and_match_identity() {
    let source = concat!(
        "enum Choice[T]:\n    Empty = 4\n    Value(T)\n",
        "fn show(x: Choice[u8]):\n    match x:\n",
        "        case Choice.Empty:\n            print(0)\n",
        "        case Choice.Value(n):\n            print(n)\n",
        "fn main():\n    show(Choice.Empty)\n    show(Choice.Value(7))\n",
        "    let text = Choice.Value(\"ok\")\n    match text:\n",
        "        case Choice.Empty:\n            print(0)\n",
        "        case Choice.Value(s):\n            print(s)\n",
    );
    let module = hir(source);
    assert_eq!(module.enums.len(), 2);
    assert_eq!(module.enums[0].variants[1].discriminant, 5);
    assert_eq!(module.enums[0].payload_offset, 4);
    assert_eq!(module.enums[1].payload_offset, 8);
    assert!(module.enums[0].copyable);
    assert!(!module.enums[1].copyable);
    parity("choices", source, 0, "0\n7\nok\n");
}

#[test]
fn generic_struct_fields_supply_context_before_literal_defaults() {
    let source = concat!(
        "struct Duo[T]:\n    left: T\n    right: T\n",
        "struct Tag[T]:\n    value: int\n",
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn main():\n    let n: u8 = 7\n",
        "    let a = Duo { right: id(2), left: n }\n",
        "    let b: Duo[u8] = a\n    print(b.left)\n    print(b.right)\n",
        "    let c = Duo { left: 4, right: 9 }\n    print(c.right)\n",
        "    let tag: Tag[bool] = Tag { value: c.left }\n    print(tag.value)\n",
    );
    parity("inferred_pair", source, 1, "7\n2\n9\n4\n");
}

#[test]
fn generic_struct_layouts_follow_ordered_arguments_and_ownership() {
    let source = concat!(
        "struct Pair[A, B]:\n    left: A\n    right: B\n",
        "struct Holder:\n    pair: Pair[u8, int]\n",
        "fn make(n: int) -> Pair[u8, int]:\n    return Pair { right: n, left: 2 }\n",
        "fn read(p: Pair[int, u8]) -> int:\n    return p.left\n",
        "fn main():\n    let a = make(42)\n    let b = Holder { pair: a }\n",
        "    print(a.left)\n    print(b.pair.right)\n",
        "    print(read(Pair { left: 9, right: 3 }))\n",
        "    let p: Pair[string, bool] = Pair { left: \"ok\", right: true }\n",
        "    let q = p\n    print(q.left)\n    print(q.right)\n",
    );
    let module = hir(source);
    let pairs: Vec<_> = module
        .structs
        .iter()
        .filter(|s| s.is_specialization)
        .collect();
    assert_eq!(pairs.len(), 3);
    assert_ne!(pairs[0].symbol, pairs[1].symbol);
    assert_eq!(pairs[0].fields[1].offset, 8);
    assert_eq!(pairs[0].layout.size, 16);
    assert!(pairs[0].copyable);
    assert!(!pairs[2].copyable);
    parity("pairs", source, 0, "2\n42\n9\nok\ntrue\n");
}

#[test]
fn nested_calls_keep_independent_results_and_contextual_literals() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn first[T](x: T, y: T) -> T:\n    return x\n",
        "fn pick[A, B](x: A, y: B) -> B:\n    return y\n",
        "fn wrap[T](x: T, n: u8) -> T:\n",
        "    let a = first(id(1), n)\n",
        "    let b: u8 = id(id(2))\n",
        "    return pick[u8, T](first(id[u8](a), b), id(id(x)))\n",
        "fn main():\n    print(wrap(true, 3))\n    print(wrap(42, 4))\n",
    );
    parity("nested", source, 8, "true\n42\n");
}

#[test]
fn generic_call_results_feed_local_bindings_and_reassignment() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn count[T](x: T, n: int) -> int:\n    return n + 1\n",
        "fn walk[T](x: T, n: int) -> T:\n",
        "    var item = id(x)\n    if n > 0:\n",
        "        let next: T = walk(item, n - 1)\n        item = id(next)\n",
        "    return item\n",
        "fn total[T](x: T) -> int:\n    var n = count(x, 2)\n    n += 1\n    return n\n",
        "fn main():\n    print(walk(7, 3))\n    print(walk(true, 1))\n    print(total(true))\n",
    );
    parity("call_locals", source, 6, "7\ntrue\n4\n");
}

#[test]
fn symbolic_locals_preserve_copy_and_move_semantics() {
    let source = concat!(
        "fn id[T](x: T) -> T:\n    return x\n",
        "fn copy_twice[T](x: T) -> T:\n    let a = x\n    var b: T = a\n",
        "    b = x\n    return id(b)\n",
        "fn select[T](take x: T, take y: T, replace: bool) -> T:\n",
        "    var item = x\n    if replace:\n        item = y\n",
        "    let saved: T = item\n    return saved\n",
        "fn main():\n    print(copy_twice(5))\n    print(copy_twice(true))\n",
        "    let a = \"a\"\n    let b = \"b\"\n    print(select(move a, move b, true))\n",
        "    let c = \"c\"\n    let d = \"d\"\n    print(select(move c, move d, false))\n",
    );
    parity("symbolic", source, 5, "5\ntrue\nb\nc\n");
}

#[test]
fn concrete_locals_are_scoped_per_generic_instance() {
    let source = concat!(
        "fn count[T](x: T, n: int) -> int:\n",
        "    var total = n\n    if n > 0:\n",
        "        let extra: int = n + 1\n        total = total + extra\n",
        "    return total\n",
        "fn main():\n    print(count(true, 3))\n    print(count(1, 0))\n",
    );
    parity("locals", source, 2, "7\n0\n");
}

#[test]
fn terminating_recursion_reuses_one_target_per_key_across_branches() {
    let source = concat!(
        "fn walk[T](x: T, n: int) -> T:\n",
        "    requires n >= 0\n",
        "    if n == 0:\n        return x\n",
        "    if n > 2:\n        return walk(x, n - 1)\n",
        "    return step(x, n - 1)\n",
        "fn step[T](x: T, n: int) -> T:\n    return walk(x, n)\n",
        "fn main():\n    print(walk(7, 5))\n    print(walk(true, 2))\n",
        "    print(step(8, 3))\n",
    );
    parity("recursive", source, 4, "7\ntrue\n8\n");
}

#[test]
fn conditional_returns_preserve_ownership_and_concrete_checks() {
    let source = concat!(
        "fn choose[T](take a: T, take b: T, first: bool) -> T:\n",
        "    if first:\n        return a\n    return b\n",
        "fn adjust[T](x: T, n: int) -> int:\n",
        "    ensures result >= 0\n    assert n >= 0\n",
        "    if n > 0:\n        if n > 5:\n            return n + 1\n",
        "        return n - 1\n    else:\n        return 0\n",
        "fn main():\n    let a = \"a\"\n    let b = \"b\"\n",
        "    print(choose(move a, move b, false))\n",
        "    let c = \"c\"\n    let d = \"d\"\n",
        "    print(choose(move c, move d, true))\n",
        "    print(adjust(true, 7))\n    print(adjust(false, 4))\n    print(adjust(1, 0))\n",
    );
    parity("branches", source, 3, "b\nc\n8\n3\n0\n");
}

#[test]
fn generic_contracts_use_concrete_parameters_across_instances() {
    let source = concat!(
        "fn guarded[T](x: T, n: int) -> T:\n",
        "    requires positive(n)\n    ensures n == old(n)\n    return x\n",
        "fn positive(n: int) -> bool:\n    return n > 0\n",
        "fn main():\n    print(guarded(1, 2))\n    print(guarded(true, 3))\n",
        "    print(guarded(4, 5))\n",
    );
    parity("contracts", source, 2, "1\ntrue\n4\n");
}

#[test]
fn invalid_templates_and_ownership_fail_before_codegen() {
    let path = std::env::temp_dir().join(format!("generic-errors-{}.yom", std::process::id()));
    for (source, code) in [
        (
            "fn bad[T](x: T):\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T) -> T:\n    return\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn log[T](x: T):\n    return\nfn bad[T](x: T):\n    let y = log(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T) -> T:\n    assert x\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn size[T](x: T) -> int:\n    return 1\nfn bad[T](x: T) -> T:\n    if size(x):\n        return x\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T) -> T:\n    break\n    return x\nfn main():\n    print(0)\n",
            "E2011",
        ),
        (
            "fn bad[T](x: T) -> T:\n    while false:\n        invariant 1\n        break\n    return x\nfn main():\n    print(0)\n",
            "E2020",
        ),
        (
            "fn bad[T](take x: T, n: int) -> int:\n    var i = 0\n    while i < n:\n        let consumed = x\n        i += 1\n    return i\nfn main():\n    let s = \"s\"\n    print(bad(move s, 2))\n",
            "E2001",
        ),
        (
            "fn count[T](x: T) -> int:\n    return 1\nfn bad[T](x: T) -> int:\n    return count(Option.Some(x))\nfn main():\n    print(bad(\"borrowed\"))\n",
            "E2001",
        ),
        (
            "fn count[T](x: T, y: T) -> int:\n    return 2\nfn bad[A, B](x: A, y: B) -> int:\n    return count(Option.Some(x), Option.Some(y))\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Wide[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\n    f: T\n    g: T\n    h: T\n    i: T\nstruct Row:\n    data: Wide[[int; 1048576]]\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Wide[T]:\n    a: T\n    b: T\n    c: T\n    d: T\n    e: T\n    f: T\n    g: T\n    h: T\n    i: T\nfn bad(x: Wide[[int; 1048576]]):\n    print(0)\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    item: T\nenum Choice[T]:\n    Value(T)\nfn bad(x: Choice[Box[Child]]):\n    let duplicate = clone(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Node:\n    next: Box[Node]\nstruct Box[T]:\n    value: T\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "enum Cycle:\n    Next(Choice[Box[Cycle]])\nenum Choice[T]:\n    Value(T)\nstruct Box[T]:\n    item: T\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "struct Box[T]:\n    item: T\nstruct Label:\n    text: string\nfn main():\n    let a = Box { item: Label { text: \"moved\" } }\n    let b = a\n    print(a.item.text)\n",
            "E2001",
        ),
        (
            "enum Choice[T]:\n    A = 4\n    B(T) = 4\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad(x: Choice[int], Choice: int):\n    match x:\n        case Choice.Value(n):\n            print(n)\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Empty\n    Value(T)\nfn main():\n    let x = Choice.Empty\n",
            "E2032",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn main():\n    let x: Choice[u8] = Choice.Value(256)\n",
            "E2008",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn main():\n    let x = Choice.Value()\n",
            "E2010",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nenum Other[T]:\n    Value(T)\nfn main():\n    match Choice.Value(1):\n        case Other.Value(n):\n            print(n)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad(x: Choice[string]):\n    match x:\n        case Choice.Value(s):\n            print(s)\nfn main():\n    print(0)\n",
            "E2001",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nresource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\nfn bad(x: Choice[Ticket]):\n    print(0)\nfn main():\n    print(0)\n",
            "E2026",
        ),
        (
            "struct Box[T]:\n    value: T\n    n: int = 0\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\n    fn count(self) -> int:\n        return 1\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Duo[T]:\n    a: T\n    b: T\nfn main():\n    let d = Duo { a: 1 }\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\nfn main():\n    let b = Box { value: 1, value: 2 }\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\nfn main():\n    let b = Box { other: 1 }\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: int\nfn main():\n    let b = Box { value: 1 }\n",
            "E2032",
        ),
        (
            "struct Duo[T]:\n    a: T\n    b: T\nfn main():\n    let d = Duo { a: true, b: \"s\" }\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\nfn main():\n    let a: Box[i8] = Box { value: 1 }\n    let b: Box[u8] = a\n",
            "E2005",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad(x: Box):\n    print(0)\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad(x: Box[int, int]):\n    print(0)\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\nfn main():\n    let a: Box[string] = Box { value: \"a\" }\n    let b = a\n    print(a.value)\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nresource Ticket:\n    id: int\n    fn close(mut self):\n        print(self.id)\nfn bad(x: Box[Ticket]):\n    print(0)\nfn main():\n    print(0)\n",
            "E2026",
        ),
        (
            "struct Box[T]:\n    value: T\n    invariant self.value == self.value\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\n    invariant self\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\n    tag: int\n    invariant self.tag\nfn main():\n    print(0)\n",
            "E2020",
        ),
        (
            "struct Box[T]:\n    value: T\n    invariant self.missing\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\n    tag: int\n    invariant self.tag > 0\nfn main():\n    var x = Box { value: true, tag: 1 }\n    x.tag = 0\n",
            "E2018",
        ),
        (
            "fn id[T](x: T) -> T:\n    return x\nfn bad[A, B](x: A) -> B:\n    return id(id(x))\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn id[T](x: T) -> T:\n    return x\nfn bad[T](x: T) -> u8:\n    return id(id(256))\nfn main():\n    print(0)\n",
            "E2008",
        ),
        (
            "fn id[T](x: T) -> T:\n    return x\nfn bad[A, B](x: A) -> A:\n    let y: B = id(x)\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[A, B](x: A) -> A:\n    let y: B = x\n    return y\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[A, B](x: A, y: B) -> A:\n    var z = x\n    z = y\n    return z\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T) -> T:\n    let y = x\n    y = x\n    return y\nfn main():\n    print(0)\n",
            "E2004",
        ),
        (
            "fn bad[T](x: T) -> T:\n    let y = x\n    return y\nfn main():\n    let s = \"s\"\n    print(bad(s))\n",
            "E2001",
        ),
        (
            "fn drop_it[T](take x: T):\n    return\nfn bad[T](take x: T):\n    drop_it(x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn drop_it[T](take x: T):\n    return\nfn bad[T](x: T):\n    drop_it(move x)\nfn main():\n    print(0)\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: Box[T]):\n    requires x.value == x.value\n    return\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: Box[T]):\n    requires x.missing > 0\n    return\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\n    tag: int\nfn bad[T](x: Box[T]) -> Box[T]:\n    ensures old(result.tag) > 0\n    return x\nfn main():\n    print(0)\n",
            "E2019",
        ),
        (
            "struct Box[T]:\n    value: T\n    tag: int\nfn bad[T](x: Box[T]):\n    requires x.tag\n    return\nfn main():\n    print(0)\n",
            "E2012",
        ),
        (
            "fn bad[T](take x: T):\n    let y = Option.None\n    return\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "fn bad[T](x: T) -> Option[T]:\n    return Option.Some(x, x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Option[T]:\n    return Option.Some(move x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Option[T]:\n    return Option.Missing(x)\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "fn bad[T](take x: T) -> Option[T]:\n    return Option.Some(true)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    return Result.Ok(x, x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    return Result.Err(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](take x: Option[T]):\n    match x:\n        case Option.Some(v):\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "fn bad[T](take x: Option[T]):\n    match x:\n        case Result.Some(v):\n            return\n        case Option.None:\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "fn add[A, B](a: A, b: B) -> int:\n    return 0\nfn bad[T](x: T) -> int:\n    return add(x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    let y = Result.Ok(x)\n    return y\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    return Result.Missing(x)\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    return Result.Err(move x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Result[T, string]:\n    return Result.Err()\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: T) -> Option[T]:\n    return Option.None(x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "fn bad[T](take x: Result[void, T], fallback: T) -> T:\n    match x:\n        case Result.Ok(v):\n            return fallback\n        case Result.Err(e):\n            return e\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: T) -> Box[T]:\n    return Box { }\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: Choice[T]) -> T:\n    match x:\n        case Choice.Value(v):\n            let y = v\n            return v\nfn main():\n    let c = Choice.Value(\"owned\")\n    print(bad(move c))\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nfn touch[T](x: T) -> int:\n    return 1\nfn both[A, B](mut x: A, y: B) -> int:\n    return 0\nfn bad[T](mut x: Box[T]) -> int:\n    return both(mut x, touch(x.value))\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "struct Box[T]:\n    value: T\nfn touch[T](x: T) -> int:\n    return 1\nfn both[A, B](x: A, mut y: B) -> int:\n    return 0\nfn bad[T](mut x: Box[T]) -> int:\n    return both(touch(x.value), mut x)\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "struct Box[T]:\n    name: string\nfn both[A, B](x: A, mut y: B) -> int:\n    return 0\nfn bad[T](mut x: Box[T]) -> int:\n    return both(x.name, mut x)\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "fn bad[T](x: T):\n    match x:\n        case Option.Some(v):\n            return\n        case Option.None:\n            return\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: Box[T]):\n    match x:\n        case Box.Value(v):\n            return\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nenum Other[T]:\n    Value(T)\nfn bad[T](take x: Choice[T]):\n    match x:\n        case Other.Value(v):\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Empty\n    Value(T)\nfn bad[T](take x: Choice[T]):\n    match x:\n        case Choice.Value(v):\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: Choice[T]):\n    match x:\n        case Choice.Value(v):\n            return\n        case Choice.Value(w):\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: Choice[T]):\n    match x:\n        case Choice.Value:\n            return\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: Choice[T], Choice: int):\n    match x:\n        case Choice.Value(v):\n            return\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Event[T]:\n    Ping\n    Update(T, int)\nfn bad[T](x: Event[T]) -> int:\n    match x:\n        case Event.Ping:\n            return 0\n        case Event.Update(item, n):\n            return n\nfn main():\n    print(bad(Event.Update(\"borrowed\", 1)))\n",
            "E2001",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](x: T) -> Choice[T]:\n    return Choice.Missing(x)\nfn main():\n    print(0)\n",
            "E2022",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](x: T) -> Choice[T]:\n    return Choice.Value()\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: T) -> Choice[T]:\n    return Choice.Value(move x)\nfn main():\n    print(0)\n",
            "E2010",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](x: T) -> Choice[T]:\n    return Choice.Value(true)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nenum Other[T]:\n    Value(T)\nfn bad[T](x: T) -> Choice[T]:\n    return Other.Value(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "enum Choice[T]:\n    Empty\n    Value(T)\nfn bad[T](x: T):\n    let y = Choice.Empty\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "enum Choice[T]:\n    Value(T)\nfn bad[T](take x: T) -> T:\n    let y = Choice.Value(x)\n    return x\nfn main():\n    let s = \"s\"\n    print(bad(move s))\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: T) -> Box[T]:\n    return Box { value: x, value: x }\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: T) -> Box[T]:\n    return Box { value: true }\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](take x: T) -> T:\n    let b = Box { value: x }\n    return x\nfn main():\n    let s = \"owned\"\n    print(bad(move s))\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nstruct Other[T]:\n    value: T\nfn read[T](x: Box[T]) -> T:\n    return x.value\nfn bad[T](x: Other[T]) -> T:\n    return read(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Pair[A, B]:\n    a: A\n    b: B\nfn check_pair[T](x: Pair[T, T]):\n    return\nfn bad[A, B](x: Pair[A, B]):\n    check_pair(x)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "struct Box[T]:\n    value: T\nfn consume[T](take x: Box[T]):\n    return\nfn bad[T](take x: Box[T]) -> Box[T]:\n    consume(move x)\n    return x\nfn main():\n    let b = Box { value: \"str\" }\n    let y = bad(move b)\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: Box[T]) -> T:\n    return x.missing\nfn main():\n    print(0)\n",
            "E2017",
        ),
        (
            "struct Box[T]:\n    value: T\nfn bad[T](x: Box[T]) -> T:\n    return x.value\nfn main():\n    print(bad(Box { value: \"owned\" }))\n",
            "E2001",
        ),
        (
            "struct Box[T]:\n    value: T\nstruct Other[T]:\n    value: T\nfn read[T](x: Box[T]) -> T:\n    return x.value\nfn main():\n    print(read(Other { value: 1 }))\n",
            "E2005",
        ),
        (
            "struct Pair[A, B]:\n    a: A\n    b: B\nfn first[T](x: Pair[T, T]) -> T:\n    return x.a\nfn main():\n    print(first(Pair { a: true, b: 1 }))\n",
            "E2032",
        ),
        (
            "struct Box[T]:\n    value: T\nfn both[A, B](x: A, mut y: B):\n    return\nfn bad[T](mut x: Box[T]):\n    both(x.value, mut x)\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "fn step(n: int) -> int:\n    return n + 1\nfn bad[T](x: T) -> int:\n    return step(true)\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn noisy(n: int) -> bool:\n    print(n)\n    return true\nfn bad[T](x: T, n: int):\n    requires noisy(n)\n    return\nfn main():\n    print(0)\n",
            "E2032",
        ),
        (
            "fn bad[T](x: T, y: T):\n    x = y\nfn main():\n    print(0)\n",
            "E2004",
        ),
        (
            "fn edit[T](mut x: T):\n    return\nfn bad[T](x: T):\n    edit(mut x)\nfn main():\n    print(0)\n",
            "E2004",
        ),
        (
            "fn both[T](mut x: T, y: T):\n    return\nfn bad[T](mut x: T):\n    both(mut x, x)\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "fn edit[T](mut x: T) -> int:\n    return 1\nfn both[T](x: T, n: int):\n    return\nfn bad[T](mut x: T):\n    both(x, edit(mut x))\nfn main():\n    print(0)\n",
            "E2021",
        ),
        (
            "fn drop_it[T](take x: T):\n    return\nfn bad[T](take x: T) -> T:\n    drop_it(move x)\n    return x\nfn main():\n    let n = 1\n    print(bad(move n))\n",
            "E2001",
        ),
        (
            "fn bad[T](take x: T) -> T:\n    let y = x\n    return x\nfn main():\n    let s = \"s\"\n    print(bad(move s))\n",
            "E2001",
        ),
        (
            "fn bad[T](x: T) -> T:\n    let n: int = true\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T) -> T:\n    let n = 1\n    n = 2\n    return x\nfn main():\n    print(0)\n",
            "E2004",
        ),
        (
            "fn bad[T](x: T, n: int) -> T:\n    if n > 0:\n        return bad(x, false)\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[A, B](a: A, b: B, flag: bool) -> A:\n    if flag:\n        return a\n    return b\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T, flag: bool) -> T:\n    if flag:\n        return x\nfn main():\n    print(0)\n",
            "E2009",
        ),
        (
            "fn bad[T](x: T, n: int) -> T:\n    if n:\n        return x\n    return x\nfn main():\n    print(0)\n",
            "E2005",
        ),
        (
            "fn bad[T](x: T, n: int) -> T:\n    requires n\n    return x\nfn main():\n    print(1)\n",
            "E2012",
        ),
        (
            "fn id[T](x: T) -> T:\n    return x\nfn bad[A, B](a: A) -> B:\n    return id(a)\nfn main():\n    print(1)\n",
            "E2005",
        ),
        (
            "fn bad[A, B](a: A) -> B:\n    return a\nfn main():\n    print(1)\n",
            "E2005",
        ),
        (
            "fn guarded[T](x: T) -> T:\n    requires x > 0\n    return x\nfn main():\n    print(guarded(1))\n",
            "E2032",
        ),
        (
            "fn transfer[T](take x: T) -> T:\n    return x\nfn main():\n    let s = \"owned\"\n    let t = transfer(move s)\n    print(s)\n",
            "E2001",
        ),
        (
            "fn borrowed[T](x: T) -> T:\n    return x\nfn main():\n    let s = \"owned\"\n    print(borrowed(s))\n",
            "E2001",
        ),
    ] {
        fs::write(&path, source).unwrap();
        let result = check_file(&path);
        assert!(!result.internal, "{:?}", result.diagnostics);
        assert!(
            result.diagnostics.iter().any(|d| d.code.as_str() == code),
            "{:?}",
            result.diagnostics
        );
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn instance_identity_includes_declaration_and_ordered_arguments() {
    let source = concat!(
        "fn left[A, B](a: A, b: B) -> A:\n    return a\n",
        "fn right[A, B](a: A, b: B) -> B:\n    return b\n",
        "fn main():\n",
        "    print(left(1, true))\n    print(right(2, false))\n",
        "    print(left(true, 3))\n    print(left(4, false))\n",
    );
    parity("identity", source, 3, "1\nfalse\ntrue\n4\n");
}

#[test]
fn merged_limit_rejects_excess_before_emitting_any_function() {
    let mut module = hir("fn id[T](x: T) -> T:\n    return x\nfn main():\n    print(id(1))\n");
    let seed = module.instances[0].clone();
    let before = module.functions.len();
    for i in 1..=yom_types::MAX_GENERIC_INSTANCES {
        let mut instance = seed.clone();
        instance.request.template = yom_resolve::SymbolId::from_index(100 + 3 * i);
        instance.request.target = yom_resolve::SymbolId::from_index(101 + 3 * i);
        instance.request.params[0].symbol = yom_resolve::SymbolId::from_index(102 + 3 * i);
        module.instances.push(instance);
    }
    let error = monomorphize(&mut module).unwrap_err();
    assert_eq!(error.code.as_str(), "E2032");
    assert_eq!(module.functions.len(), before);
    module.instances.pop();
    let layout = hir("struct Box[T]:\n    value: T\nfn main():\n    let b = Box { value: 1 }\n");
    module.structs.extend(layout.structs);
    assert_eq!(
        monomorphize(&mut module).unwrap_err().code.as_str(),
        "E2032"
    );
    module.structs.clear();
    let choice = hir("enum Choice[T]:\n    Value(T)\nfn main():\n    let c = Choice.Value(1)\n");
    module.enums.extend(choice.enums);
    assert!(monomorphize(&mut module).is_err());
    module.enums.clear();
    assert_eq!(
        monomorphize(&mut module).unwrap(),
        yom_types::MAX_GENERIC_INSTANCES
    );
}

#[test]
#[ignore = "manual same-host release measurement, ADR-032"]
fn specialization_cost() {
    for (label, header, calls, count) in [
        ("concrete", "id(x: int) -> int", "id(1)", 0),
        ("generic", "id[T](x: T) -> T", "id(1)", 1),
        ("repeated", "id[T](x: T) -> T", "id(id(id(id(1))))", 1),
        (
            "distinct",
            "id[T](x: T) -> T",
            "id(id(1))\n    let a = id[u8](1)\n    let b = id[i32](1)\n    let c = id[u16](1)",
            4,
        ),
    ] {
        let source =
            format!("fn {header}:\n    return x\nfn main():\n    let n = {calls}\n    print(n)\n");
        let bytes = parity(label, &source, count, "1\n");
        let template = hir(&source);
        let mut times = [0; 5];
        for t in &mut times {
            let mut module = template.clone();
            let start = Instant::now();
            let emitted = monomorphize(&mut module).unwrap();
            *t = start.elapsed().as_nanos();
            assert_eq!(emitted, count);
        }
        times.sort();
        println!(
            "{label}: instances={count}, bytes={bytes}, median_ns={}",
            times[2]
        );
    }
}
